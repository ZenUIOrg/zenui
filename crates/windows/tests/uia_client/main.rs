#![cfg(windows)]
#![allow(unused_braces)]

//! 自动化 UIA client 验收：在隐藏窗口上用系统 UIA 客户端查找节点、读取属性、
//! 调用 pattern 并断言事件。
//!
//! 这不是 provider 单元测试：客户端通过 `IUIAutomation::ElementFromHandle`
//! 让 UIA 核心向宿主发送 `WM_GETOBJECT`，再按客户端协议读取已发布树、取回
//! pattern 接口并经 provider 动作队列写入。真实 Narrator、Inspect 与
//! Accessibility Insights 仍是人工验收；本目标证明可重复的客户端契约。
//!
//! 隐藏窗口共享显示与合成资源，因此同一进程内串行执行（harness 的锁兜底），
//! CI 的 windows-host 批次再加 `--test-threads=1`。等待全部有上限，失败输出
//! 客户端可见的树；不创建桥接进程或第二份界面。

// `zenui-macro` 展开使用 `::zenui::…` 绝对路径；把 runtime 暴露为 `zenui`。
extern crate zenui_runtime as zenui;

mod harness;
mod probes;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use windows::Win32::UI::Accessibility::{
    IUIAutomationInvokePattern, IUIAutomationScrollItemPattern, IUIAutomationScrollPattern,
    IUIAutomationSelectionItemPattern, IUIAutomationSelectionPattern, IUIAutomationTextPattern,
    IUIAutomationTogglePattern, IUIAutomationValuePattern, ScrollAmount_LargeDecrement,
    ScrollAmount_LargeIncrement, ScrollAmount_NoAmount, StructureChangeType_ChildAdded,
    StructureChangeType_ChildRemoved, ToggleState_Off, ToggleState_On,
    UIA_AcceleratorKeyPropertyId, UIA_AccessKeyPropertyId, UIA_ButtonControlTypeId,
    UIA_DataItemControlTypeId, UIA_EditControlTypeId,
    UIA_ExpandCollapseExpandCollapseStatePropertyId, UIA_GridColumnCountPropertyId,
    UIA_GridItemColumnPropertyId, UIA_GridItemColumnSpanPropertyId, UIA_GridItemRowPropertyId,
    UIA_GridItemRowSpanPropertyId, UIA_GridRowCountPropertyId, UIA_HeaderItemControlTypeId,
    UIA_HeadingLevelPropertyId, UIA_HelpTextPropertyId, UIA_InvokePatternId,
    UIA_IsDataValidForFormPropertyId, UIA_IsDialogPropertyId, UIA_IsRequiredForFormPropertyId,
    UIA_ItemStatusPropertyId, UIA_LevelPropertyId, UIA_LiveSettingPropertyId,
    UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_PaneControlTypeId,
    UIA_PositionInSetPropertyId, UIA_ScrollItemPatternId, UIA_ScrollPatternId,
    UIA_ScrollPatternNoScroll, UIA_SelectionItem_ElementSelectedEventId,
    UIA_SelectionItemIsSelectedPropertyId, UIA_SelectionItemPatternId, UIA_SelectionPatternId,
    UIA_SizeOfSetPropertyId, UIA_TableControlTypeId, UIA_TableRowOrColumnMajorPropertyId,
    UIA_TextControlTypeId, UIA_TextPatternId, UIA_TogglePatternId, UIA_ToggleToggleStatePropertyId,
    UIA_ToolTipControlTypeId, UIA_TreeItemControlTypeId, UIA_ValuePatternId,
    UIA_ValueValuePropertyId, UIA_WindowControlTypeId, UIA_WindowIsModalPropertyId,
    UIA_WindowIsTopmostPropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::BSTR;
use zenui_demo::open_todo_window;
use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

use harness::{
    EventKind, EventLog, EventValue, MAIN, QUIET_WINDOW, UiaHarness, automation_id, bool_property,
    bstr_property, control_type, current_is_enabled, current_is_keyboard_focusable,
    current_is_offscreen, current_rect, i32_property, name, native_client_rect, pattern,
    runtime_id, serial_guard,
};
use probes::{
    DataGridProbe, EventState, EventsProbe, MultilineProbe, PatternState, PatternsProbe,
    ScrollProbe,
};

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

#[test]
fn a_uia_client_reads_the_published_root_element() {
    let _serial = serial_guard();
    let harness = UiaHarness::open(|runtime| {
        open_todo_window(runtime).expect("declare and open the todo window");
    });
    let hwnd = harness.hwnd();
    let root = harness.root();

    assert_eq!(
        control_type(&root),
        UIA_WindowControlTypeId.0,
        "the root element reports the window control type"
    );
    assert_eq!(
        name(&root),
        "ZenUI Todo",
        "the root element reads the published window name"
    );
    assert_eq!(
        unsafe { root.CurrentNativeWindowHandle() }
            .expect("read the native handle")
            .0,
        hwnd.0,
        "the root element reports its native window handle"
    );
    assert_eq!(
        unsafe { root.CurrentProcessId() }.expect("read the process id"),
        std::process::id() as i32,
        "the root belongs to this test process"
    );
    assert_eq!(
        unsafe { root.CurrentFrameworkId() }
            .expect("read the framework id")
            .to_string(),
        "ZenUI"
    );
    assert_eq!(
        unsafe { root.CurrentClassName() }
            .expect("read the class name")
            .to_string(),
        "ZenUIHostWindow"
    );

    let (left, top, width, height) = native_client_rect(hwnd);
    let bounds = current_rect(&root);
    assert!(
        (bounds.left - left).abs() <= 1
            && (bounds.top - top).abs() <= 1
            && (bounds.right - (left + width)).abs() <= 1
            && (bounds.bottom - (top + height)).abs() <= 1,
        "the root rectangle is the native client area: {bounds:?} vs ({left},{top},{width},{height})"
    );

    let draft = harness.find_named("What needs to be done?");
    assert_eq!(
        control_type(&draft),
        windows::Win32::UI::Accessibility::UIA_EditControlTypeId.0,
        "text inputs map to the Edit control type"
    );
    assert!(current_is_enabled(&draft));
    assert!(current_is_keyboard_focusable(&draft));
    assert!(!current_is_offscreen(&draft));

    let add = harness.find_named("Add");
    assert_eq!(control_type(&add), UIA_ButtonControlTypeId.0);
    assert!(current_is_enabled(&add));

    // 条件查询返回全部按钮，与按名称找到的节点一致。
    let buttons = harness.find_all_control_type(UIA_ButtonControlTypeId.0);
    assert!(
        buttons.iter().any(|button| name(button) == "Add"),
        "the ControlType condition includes the Add button"
    );

    // Raw View 遍历：根有子节点，按钮的父节点是提交的 form group。
    // 安全：只在当前发布上导航；隐藏窗口的 provider 由宿主线程应答。
    let walker = unsafe { harness.automation().RawViewWalker() }.expect("the raw view walker");
    let first = unsafe { walker.GetFirstChildElement(&root) }.expect("the root has children");
    let parent =
        unsafe { walker.GetParentElement(&first) }.expect("a child navigates to its parent");
    assert_eq!(
        unsafe { parent.CurrentNativeWindowHandle() }
            .expect("the parent is the window root")
            .0,
        hwnd.0
    );
    let parent = unsafe { walker.GetParentElement(&add) }.expect("the button has a parent");
    assert_eq!(
        name(&parent),
        "Add task",
        "the button sits in the committed form group"
    );

    let descendants = harness.descendants();
    assert!(
        descendants.len() > 10,
        "the client sees the committed tree, got {} descendants",
        descendants.len()
    );
}

#[component]
fn OverlayClientProbe() -> MountResult<MountPlan> {
    view! {
        <view role="main">
            <view role="dialog" modal={true} aria:label="Confirm delete">
                <button aria:label="Delete" on:click={move || {}}>"Delete"</button>
            </view>
            <view role="dialog" aria:label="Background dialog">
                <text>"Background"</text>
            </view>
            <view role="menu" aria:label="Actions">
                <view role="menuitem" aria:label="Open" selected={true} />
                <view
                    role="menuitem"
                    aria:label="More"
                    expanded={false}
                    on:change={move |_expanded: bool| {}}
                />
            </view>
            <view role="tooltip" aria:label="Tip text" />
            <view role="status"><text>"Saved 2 items"</text></view>
            <view role="alert"><text>"Connection lost"</text></view>
        </view>
    }
}

#[test]
fn a_uia_client_reads_overlay_dialog_live_menu_and_tooltip_contracts() {
    let _serial = serial_guard();
    let harness = UiaHarness::open(|runtime| {
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new(MAIN)
                        .primary()
                        .titled("ZenUI Overlays")
                        .sized(480, 360),
                    |_| view! { <OverlayClientProbe /> },
                )?;
                Ok(())
            })
            .expect("declare the overlay window");
        runtime.show(MAIN).expect("show the overlay window");
    });
    let root = harness.root();
    assert_eq!(control_type(&root), UIA_WindowControlTypeId.0);

    let dialog = harness.find_named("Confirm delete");
    assert_eq!(
        control_type(&dialog),
        UIA_PaneControlTypeId.0,
        "in-window dialogs are Pane elements"
    );
    assert!(bool_property(&dialog, UIA_IsDialogPropertyId));
    assert!(
        bool_property(&dialog, UIA_WindowIsModalPropertyId),
        "the modal dialog reports IsModal through the committed modal state"
    );
    assert!(
        bool_property(&dialog, UIA_WindowIsTopmostPropertyId),
        "the only modal dialog is the topmost scope"
    );
    let background_dialog = harness.find_named("Background dialog");
    assert!(bool_property(&background_dialog, UIA_IsDialogPropertyId));
    assert!(
        !bool_property(&background_dialog, UIA_WindowIsModalPropertyId),
        "a non-modal dialog reports IsModal=false"
    );
    assert!(
        !bool_property(&background_dialog, UIA_WindowIsTopmostPropertyId),
        "a dialog outside the topmost modal scope is not topmost"
    );

    let menu = harness.find_named("Actions");
    assert_eq!(control_type(&menu), UIA_MenuControlTypeId.0);
    let more = harness.find_named("More");
    assert_eq!(control_type(&more), UIA_MenuItemControlTypeId.0);
    assert_eq!(
        i32_property(&more, UIA_ExpandCollapseExpandCollapseStatePropertyId),
        0,
        "the submenu item reports collapsed"
    );
    let open = harness.find_named("Open");
    assert!(
        bool_property(&open, UIA_SelectionItemIsSelectedPropertyId),
        "the menu item exposes the committed selection state"
    );

    let tip = harness.find_named("Tip text");
    assert_eq!(control_type(&tip), UIA_ToolTipControlTypeId.0);

    let status = harness.find_named("Saved 2 items");
    assert_eq!(
        i32_property(&status, UIA_LiveSettingPropertyId),
        1,
        "role=status reads as polite"
    );
    let alert = harness.find_named("Connection lost");
    assert_eq!(
        i32_property(&alert, UIA_LiveSettingPropertyId),
        2,
        "role=alert reads as assertive"
    );

    // 按钮仍以标准 Invoke 目标出现；证明 overlay 契约没有改变基础映射。
    let delete = harness.find_named("Delete");
    assert_eq!(control_type(&delete), UIA_ButtonControlTypeId.0);
    assert!(
        pattern::<IUIAutomationInvokePattern>(&delete, UIA_InvokePatternId).is_ok(),
        "the dialog button exposes the committed Invoke pattern"
    );
}

#[component]
fn AccessKeyClientProbe() -> MountResult<MountPlan> {
    view! {
        <view role="main">
            <button aria:label="Save" access-key="s" on:click={|| {}}>"Save"</button>
        </view>
    }
}

#[test]
fn a_uia_client_reads_access_key_and_accelerator_key() {
    let _serial = serial_guard();
    let harness = UiaHarness::open(|runtime| {
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new(MAIN)
                        .primary()
                        .titled("ZenUI Access Keys")
                        .sized(320, 160),
                    |_| view! { <AccessKeyClientProbe /> },
                )?;
                Ok(())
            })
            .expect("declare the access key window");
        runtime.show(MAIN).expect("show the access key window");
    });

    let save = harness.find_named("Save");
    assert_eq!(bstr_property(&save, UIA_AccessKeyPropertyId), "Alt+S");
    assert_eq!(
        bstr_property(&save, UIA_AcceleratorKeyPropertyId),
        "Alt+S",
        "ZenUI access keys report the same Alt combination for both properties"
    );
}

#[component]
fn StructureClientProbe() -> MountResult<MountPlan> {
    view! {
        <view role="main">
            <view role="heading" level="3" aria:label="Scores section" />
            <view role="table" aria:label="Scores table">
                <view role="row" aria:label="Header row">
                    <view role="columnheader" aria:label="Player" />
                    <view role="columnheader" aria:label="Points" />
                </view>
                <view role="row" aria:label="Ada row">
                    <view role="rowheader" aria:label="Ada" />
                    <view role="cell" aria:label="Ada points" />
                </view>
            </view>
            <view role="tree" aria:label="Files">
                <view
                    role="treeitem"
                    aria:label="src"
                    expanded={false}
                    on:change={move |_expanded: bool| {}}
                >
                    <view role="treeitem" aria:label="main.rs" />
                </view>
                <view
                    role="treeitem"
                    aria:label="README"
                    selected={false}
                    on:change={move |_selected: bool| {}}
                />
            </view>
        </view>
    }
}

#[test]
fn a_uia_client_reads_grid_table_and_tree_structure_properties() {
    let _serial = serial_guard();
    let harness = UiaHarness::open(|runtime| {
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new(MAIN)
                        .primary()
                        .titled("ZenUI Structures")
                        .sized(480, 360),
                    |_| view! { <StructureClientProbe /> },
                )?;
                Ok(())
            })
            .expect("declare the structure window");
        runtime.show(MAIN).expect("show the structure window");
    });

    let table = harness.find_named("Scores table");
    assert_eq!(control_type(&table), UIA_TableControlTypeId.0);
    assert_eq!(
        i32_property(&table, UIA_GridRowCountPropertyId),
        2,
        "the client reads the committed grid row count"
    );
    assert_eq!(
        i32_property(&table, UIA_GridColumnCountPropertyId),
        2,
        "the client reads the committed grid column count"
    );
    assert_eq!(
        i32_property(&table, UIA_TableRowOrColumnMajorPropertyId),
        0,
        "tables report row-major order"
    );

    let header = harness.find_named("Player");
    assert_eq!(
        control_type(&header),
        UIA_HeaderItemControlTypeId.0,
        "header cells use the HeaderItem control type"
    );
    let cell = harness.find_named("Ada points");
    assert_eq!(control_type(&cell), UIA_DataItemControlTypeId.0);
    assert_eq!(i32_property(&cell, UIA_GridItemRowPropertyId), 1);
    assert_eq!(i32_property(&cell, UIA_GridItemColumnPropertyId), 1);
    assert_eq!(i32_property(&cell, UIA_GridItemRowSpanPropertyId), 1);
    assert_eq!(i32_property(&cell, UIA_GridItemColumnSpanPropertyId), 1);

    let heading = harness.find_named("Scores section");
    assert_eq!(control_type(&heading), UIA_TextControlTypeId.0);
    assert_eq!(
        i32_property(&heading, UIA_HeadingLevelPropertyId),
        3,
        "a heading publishes its level as HeadingLevel"
    );

    let src = harness.find_named("src");
    assert_eq!(control_type(&src), UIA_TreeItemControlTypeId.0);
    assert_eq!(i32_property(&src, UIA_LevelPropertyId), 1);
    assert_eq!(i32_property(&src, UIA_PositionInSetPropertyId), 1);
    assert_eq!(i32_property(&src, UIA_SizeOfSetPropertyId), 2);
    assert_eq!(
        i32_property(&src, UIA_ExpandCollapseExpandCollapseStatePropertyId),
        0,
        "the tree item reports its committed collapsed state"
    );
    let nested = harness.find_named("main.rs");
    assert_eq!(i32_property(&nested, UIA_LevelPropertyId), 2);
    assert_eq!(i32_property(&nested, UIA_PositionInSetPropertyId), 1);
    assert_eq!(i32_property(&nested, UIA_SizeOfSetPropertyId), 1);
    let readme = harness.find_named("README");
    assert!(
        !bool_property(&readme, UIA_SelectionItemIsSelectedPropertyId),
        "the client reads the committed tree selection state"
    );
}

#[test]
fn a_uia_client_invokes_toggles_values_and_selects_through_patterns() {
    let _serial = serial_guard();
    let probe = leak(PatternState::default());
    let harness = UiaHarness::open(move |runtime| {
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new(MAIN)
                        .primary()
                        .titled("ZenUI Patterns")
                        .sized(480, 360),
                    move |_| view! { <PatternsProbe state={probe} /> },
                )?;
                Ok(())
            })
            .expect("declare the pattern window");
        runtime.show(MAIN).expect("show the pattern window");
    });

    // AutomationId 条件查询与元素身份。
    let flag = harness.find_by_automation_id("flag");
    assert_eq!(name(&flag), "Flag");
    assert_eq!(automation_id(&harness.find_named("Note")), "note");

    // Invoke：一个动作恰好一次点击，runtime ID 跨发布保持。
    let act = harness.find_named("Act");
    let invoke: IUIAutomationInvokePattern =
        pattern(&act, UIA_InvokePatternId).expect("the button exposes Invoke");
    let act_id = runtime_id(&act);
    unsafe { invoke.Invoke() }.expect("Invoke queues one click");
    harness.wait("the click handler ran once", || {
        probe.clicks.load(Ordering::SeqCst) == 1
    });
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        1,
        "Invoke dispatches exactly one click"
    );
    assert_eq!(
        runtime_id(&act),
        act_id,
        "the node keeps its provider runtime id across publications"
    );

    // 禁用的目标仍暴露已提交的 pattern，但 UI 线程按最新快照丢弃动作。
    let locked = harness.find_named("Locked");
    assert!(!current_is_enabled(&locked));
    let locked_invoke: IUIAutomationInvokePattern = pattern(&locked, UIA_InvokePatternId)
        .expect("a disabled button keeps the committed action");
    let rejected =
        unsafe { locked_invoke.Invoke() }.expect_err("a disabled target rejects the write");
    assert_eq!(
        rejected.code().0 as u32,
        windows::Win32::UI::Accessibility::UIA_E_ELEMENTNOTAVAILABLE,
        "a disabled target reports an unavailable element"
    );
    unsafe { invoke.Invoke() }.expect("invoke the enabled button again as a barrier");
    harness.wait("the barrier click ran", || {
        probe.clicks.load(Ordering::SeqCst) == 2
    });
    assert_eq!(
        probe.locked_clicks.load(Ordering::SeqCst),
        0,
        "the disabled button never runs its handler"
    );

    // Toggle：读取已提交状态，翻转后客户端读到新状态。
    let flag = harness.find_by_automation_id("flag");
    assert_eq!(
        i32_property(&flag, UIA_ToggleToggleStatePropertyId),
        ToggleState_Off.0
    );
    assert!(current_is_keyboard_focusable(&flag));
    let toggle: IUIAutomationTogglePattern =
        pattern(&flag, UIA_TogglePatternId).expect("the checkbox exposes Toggle");
    assert_eq!(
        unsafe { toggle.CurrentToggleState() }
            .expect("read the toggle state")
            .0,
        ToggleState_Off.0
    );
    unsafe { toggle.Toggle() }.expect("Toggle queues one change");
    harness.wait("the checkbox reports On", || {
        i32_property(&flag, UIA_ToggleToggleStatePropertyId) == ToggleState_On.0
    });
    assert_eq!(
        unsafe { toggle.CurrentToggleState() }
            .expect("read the toggle state")
            .0,
        ToggleState_On.0
    );
    assert_eq!(
        probe.changes.load(Ordering::SeqCst),
        1,
        "Toggle dispatches exactly one change"
    );

    // Value：读写已提交文本，TextPattern 读取同一份文档。
    let note = harness.find_by_automation_id("note");
    let value: IUIAutomationValuePattern =
        pattern(&note, UIA_ValuePatternId).expect("the text input exposes Value");
    assert_eq!(
        unsafe { value.CurrentValue() }
            .expect("read the current value")
            .to_string(),
        "seed"
    );
    assert!(
        !unsafe { value.CurrentIsReadOnly() }
            .expect("read the read-only state")
            .as_bool()
    );
    unsafe { value.SetValue(&BSTR::from("client text")) }.expect("SetValue queues one replacement");
    harness.wait("the value settles", || {
        unsafe { value.CurrentValue() }
            .map(|current| current.to_string().as_str() == "client text")
            .unwrap_or(false)
    });
    assert_eq!(
        probe.inputs.lock().expect("inputs").clone(),
        vec![String::from("client text")],
        "SetValue dispatches exactly one input"
    );
    let text: IUIAutomationTextPattern =
        pattern(&note, UIA_TextPatternId).expect("the Edit exposes TextPattern");
    let document = unsafe { text.DocumentRange() }.expect("the document range");
    assert_eq!(
        unsafe { document.GetText(-1) }
            .expect("read the document text")
            .to_string(),
        "client text"
    );

    // Selection：容器声明单选，Select 排他并同步两个已发布状态。
    let choices = harness.find_named("Choices");
    let selection: IUIAutomationSelectionPattern =
        pattern(&choices, UIA_SelectionPatternId).expect("the list exposes Selection");
    assert!(
        !unsafe { selection.CurrentCanSelectMultiple() }
            .expect("read CanSelectMultiple")
            .as_bool()
    );
    assert!(
        !unsafe { selection.CurrentIsSelectionRequired() }
            .expect("read IsSelectionRequired")
            .as_bool()
    );
    let alpha = harness.find_named("Alpha");
    let beta = harness.find_named("Beta");
    let alpha_item: IUIAutomationSelectionItemPattern =
        pattern(&alpha, UIA_SelectionItemPatternId).expect("Alpha exposes SelectionItem");
    let beta_item: IUIAutomationSelectionItemPattern =
        pattern(&beta, UIA_SelectionItemPatternId).expect("Beta exposes SelectionItem");
    assert!(
        unsafe { alpha_item.CurrentIsSelected() }
            .expect("read the initial selection")
            .as_bool()
    );
    assert!(
        !unsafe { beta_item.CurrentIsSelected() }
            .expect("read the initial selection")
            .as_bool()
    );
    unsafe { beta_item.Select() }.expect("Select queues one selection");
    harness.wait("Beta becomes the only selected item", || {
        unsafe { beta_item.CurrentIsSelected() }
            .map(|selected| selected.as_bool())
            .unwrap_or(false)
            && !unsafe { alpha_item.CurrentIsSelected() }
                .map(|selected| selected.as_bool())
                .unwrap_or(true)
    });
    let selected = unsafe { selection.GetCurrentSelection() }.expect("read the current selection");
    assert_eq!(unsafe { selected.Length() }.expect("selection length"), 1);
    let only = unsafe { selected.GetElement(0) }.expect("the selected element");
    assert_eq!(name(&only), "Beta");
    let container = unsafe { beta_item.CurrentSelectionContainer() }
        .expect("the item reports its selection container");
    assert_eq!(name(&container), "Choices");
    assert!(
        unsafe { alpha_item.AddToSelection() }.is_err(),
        "a single-select container rejects AddToSelection"
    );

    // 缺失的 pattern 与动作不是同一个概念：普通文本没有 Invoke/Value，
    // 纯按钮没有 Toggle。
    let caption = harness.find_named("Caption");
    assert!(pattern::<IUIAutomationInvokePattern>(&caption, UIA_InvokePatternId).is_err());
    assert!(pattern::<IUIAutomationValuePattern>(&caption, UIA_ValuePatternId).is_err());
    assert!(
        pattern::<IUIAutomationTogglePattern>(&act, UIA_TogglePatternId).is_err(),
        "a plain button has no Toggle pattern"
    );
}

#[test]
fn a_uia_client_reads_a_multiline_document_and_scrolls_its_internal_viewport() {
    let _serial = serial_guard();
    let harness = UiaHarness::open(|runtime| {
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new(MAIN)
                        .primary()
                        .titled("ZenUI Multiline")
                        .sized(480, 360),
                    |_| view! { <MultilineProbe /> },
                )?;
                Ok(())
            })
            .expect("declare the multiline window");
        runtime.show(MAIN).expect("show the multiline window");
    });

    let notes = harness.find_by_automation_id("notes");
    assert_eq!(control_type(&notes), UIA_EditControlTypeId.0);
    assert_eq!(name(&notes), "Notes");
    assert_eq!(
        bstr_property(&notes, UIA_HelpTextPropertyId),
        "Shared with the team.",
        "described-by supplies HelpText"
    );
    assert!(
        bool_property(&notes, UIA_IsRequiredForFormPropertyId),
        "required maps to IsRequiredForForm"
    );
    assert!(
        !bool_property(&notes, UIA_IsDataValidForFormPropertyId),
        "invalid maps to IsDataValidForForm=false"
    );
    let expected = "line1\nline2\nline3\nline4\nline5\nline6";

    // TextPattern 的文档是已提交的整段值，换行保留。
    let text: IUIAutomationTextPattern =
        pattern(&notes, UIA_TextPatternId).expect("the multiline Edit exposes TextPattern");
    let document = unsafe { text.DocumentRange() }.expect("the document range");
    assert_eq!(
        unsafe { document.GetText(-1) }
            .expect("read the document text")
            .to_string(),
        expected
    );

    // 内部视口自己暴露 ScrollPattern；窗口根没有可滚动内容。
    assert!(
        pattern::<IUIAutomationScrollPattern>(&harness.root(), UIA_ScrollPatternId).is_err(),
        "a window whose content fits does not expose ScrollPattern"
    );
    let scroll: IUIAutomationScrollPattern =
        pattern(&notes, UIA_ScrollPatternId).expect("the multiline viewport exposes Scroll");
    assert!(
        unsafe { scroll.CurrentVerticallyScrollable() }
            .expect("read vertically scrollable")
            .as_bool()
    );
    assert!(
        !unsafe { scroll.CurrentHorizontallyScrollable() }
            .expect("read horizontally scrollable")
            .as_bool()
    );
    let view_size = unsafe { scroll.CurrentVerticalViewSize() }.expect("read the view size");
    assert!(
        (0.0..100.0).contains(&view_size),
        "the visible portion is smaller than the document: {view_size}"
    );
    assert_eq!(
        unsafe { scroll.CurrentVerticalScrollPercent() }.expect("read the initial percent"),
        0.0
    );
    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }
        .expect("scroll to the end");
    harness.wait("the multiline viewport scrolls to the end", || {
        unsafe { scroll.CurrentVerticalScrollPercent() }
            .map(|percent| (percent - 100.0).abs() < 0.5)
            .unwrap_or(false)
    });

    // 滚动只改变呈现偏移，TextPattern 文档保持完整。
    let document = unsafe { text.DocumentRange() }.expect("the document range after scrolling");
    assert_eq!(
        unsafe { document.GetText(-1) }
            .expect("read the document after scrolling")
            .to_string(),
        expected
    );

    // 只读多行仍可读取文档，Value 面报告只读。
    let locked = harness.find_by_automation_id("locked-notes");
    assert_eq!(name(&locked), "Locked notes");
    let value: IUIAutomationValuePattern =
        pattern(&locked, UIA_ValuePatternId).expect("read-only multiline exposes Value");
    assert!(
        unsafe { value.CurrentIsReadOnly() }
            .expect("read the read-only flag")
            .as_bool()
    );
    let locked_text: IUIAutomationTextPattern =
        pattern(&locked, UIA_TextPatternId).expect("read-only multiline exposes TextPattern");
    let locked_document = unsafe { locked_text.DocumentRange() }.expect("the read-only document");
    assert_eq!(
        unsafe { locked_document.GetText(-1) }
            .expect("read the read-only document")
            .to_string(),
        "read only\ntext"
    );
}

#[test]
fn a_uia_client_scrolls_the_root_and_reveals_offscreen_items() {
    let _serial = serial_guard();
    let harness = UiaHarness::open(|runtime| {
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new(MAIN)
                        .primary()
                        .titled("ZenUI Scroll")
                        .sized(320, 200),
                    |_| view! { <ScrollProbe /> },
                )?;
                Ok(())
            })
            .expect("declare the scroll window");
        runtime.show(MAIN).expect("show the scroll window");
    });

    let root = harness.root();
    let scroll: IUIAutomationScrollPattern =
        pattern(&root, UIA_ScrollPatternId).expect("the window root exposes Scroll");
    assert!(
        unsafe { scroll.CurrentVerticallyScrollable() }
            .expect("read VerticallyScrollable")
            .as_bool()
    );
    let view_size = unsafe { scroll.CurrentVerticalViewSize() }.expect("read VerticalViewSize");
    assert!(
        (19.0..=21.0).contains(&view_size),
        "the root reports the committed viewport fraction, got {view_size}"
    );
    assert_eq!(
        unsafe { scroll.CurrentVerticalScrollPercent() }.expect("read VerticalScrollPercent"),
        0.0
    );
    assert!(
        !unsafe { scroll.CurrentHorizontallyScrollable() }
            .expect("read HorizontallyScrollable")
            .as_bool()
    );
    assert_eq!(
        unsafe { scroll.CurrentHorizontalScrollPercent() }.expect("read HorizontalScrollPercent"),
        UIA_ScrollPatternNoScroll
    );
    assert_eq!(
        unsafe { scroll.CurrentHorizontalViewSize() }.expect("read HorizontalViewSize"),
        UIA_ScrollPatternNoScroll
    );

    let top = harness.find_named("Top row");
    let bottom = harness.find_named("Bottom row");
    let root_rect = current_rect(&root);
    assert!(!current_is_offscreen(&top));
    assert!(
        current_is_offscreen(&bottom),
        "the bottom row starts outside the viewport"
    );
    let top_at_zero = current_rect(&top);
    assert!(
        top_at_zero.bottom > top_at_zero.top,
        "an on-screen element reports a non-empty rectangle: {top_at_zero:?}"
    );

    // 50%：百分比来自已应用偏移；顶部行离开视口。客户端对完全离屏的元素
    // 返回空矩形，所以这里用 IsOffscreen 而不是边界位移判断。
    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 50.0) }
        .expect("scroll to 50 percent");
    harness.wait("the root reports 50 percent", || {
        unsafe { scroll.CurrentVerticalScrollPercent() }
            .map(|percent| (percent - 50.0).abs() < 0.5)
            .unwrap_or(false)
    });
    assert!(
        current_is_offscreen(&top),
        "the top row leaves the viewport at half scroll"
    );
    assert!(
        current_is_offscreen(&bottom),
        "the bottom row is still below the viewport at half scroll"
    );

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }
        .expect("scroll to the end");
    harness.wait("the root reports 100 percent", || {
        unsafe { scroll.CurrentVerticalScrollPercent() }
            .map(|percent| (percent - 100.0).abs() < 0.5)
            .unwrap_or(false)
    });
    assert!(!current_is_offscreen(&bottom), "the bottom row is revealed");
    assert!(
        current_is_offscreen(&top),
        "the top row leaves the viewport"
    );
    let bottom_at_end = current_rect(&bottom);
    assert!(
        bottom_at_end.bottom > bottom_at_end.top,
        "the revealed row reports its committed rectangle: {bottom_at_end:?}"
    );
    assert!(
        bottom_at_end.top >= root_rect.top && bottom_at_end.bottom <= root_rect.bottom + 1,
        "the revealed row sits inside the window client area: {bottom_at_end:?} vs {root_rect:?}"
    );

    let item: IUIAutomationScrollItemPattern =
        pattern(&top, UIA_ScrollItemPatternId).expect("scrolled nodes expose ScrollItem");
    unsafe { item.ScrollIntoView() }.expect("ScrollIntoView queues one reveal");
    harness.wait("ScrollItem reveals the top row", || {
        !current_is_offscreen(&top)
    });
    let revealed =
        unsafe { scroll.CurrentVerticalScrollPercent() }.expect("read the revealed percent");
    assert!(
        revealed < 5.0,
        "revealing the first content row returns near the top, got {revealed}"
    );

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeIncrement) }
        .expect("a large increment queues one scroll");
    harness.wait("the large increment moves down", || {
        unsafe { scroll.CurrentVerticalScrollPercent() }
            .map(|percent| percent > revealed + 1.0)
            .unwrap_or(false)
    });
    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeDecrement) }
        .expect("a large decrement queues one scroll");
    harness.wait(
        "the large decrement returns to the revealed position",
        || {
            unsafe { scroll.CurrentVerticalScrollPercent() }
                .map(|percent| (percent - revealed).abs() < 0.5)
                .unwrap_or(false)
        },
    );

    assert!(
        unsafe { scroll.SetScrollPercent(50.0, UIA_ScrollPatternNoScroll) }.is_err(),
        "the fixed horizontal surface rejects a horizontal percentage"
    );
}

#[test]
fn a_uia_client_observes_structure_property_and_selection_events() {
    let _serial = serial_guard();
    let state = leak(EventState::default());
    let harness = UiaHarness::open(move |runtime| {
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new(MAIN)
                        .primary()
                        .titled("ZenUI Events")
                        .sized(480, 360),
                    move |_| view! { <EventsProbe state={state} /> },
                )?;
                Ok(())
            })
            .expect("declare the events window");
        runtime.show(MAIN).expect("show the events window");
    });

    let structure = EventLog::new();
    let properties = EventLog::new();
    let selections = EventLog::new();
    let focus = EventLog::new();
    // 结构变化会让进程内客户端的 HWND 根元素退回宿主原生子树；片段内容锚点
    // 仍然解析当前发布树，因此所有读取都从这个锚点开始。
    let toggle_child = harness.find_named("Toggle child");
    let content = harness.content_root_of(&toggle_child);
    harness.add_structure_handler(&content, Arc::clone(&structure));
    harness.add_property_handler(
        &content,
        &[
            UIA_ToggleToggleStatePropertyId,
            UIA_ValueValuePropertyId,
            UIA_SelectionItemIsSelectedPropertyId,
        ],
        Arc::clone(&properties),
    );
    harness.add_automation_handler(
        UIA_SelectionItem_ElementSelectedEventId,
        &content,
        Arc::clone(&selections),
    );
    harness.add_focus_handler(Arc::clone(&focus));
    harness.quiet(Duration::from_millis(50));
    structure.clear();
    properties.clear();
    selections.clear();
    focus.clear();

    // 结构：一次动作挂载一个子节点，投递一条 ChildAdded；再移除投递一条
    // ChildRemoved。事件记录按阶段清空；相邻重复是进程内客户端的 OS 投递
    // 重复，由 distinct_count 折叠。
    let invoke: IUIAutomationInvokePattern =
        pattern(&toggle_child, UIA_InvokePatternId).expect("the button exposes Invoke");
    unsafe { invoke.Invoke() }.expect("invoke the toggle button");
    harness.wait("the added child is published", || {
        harness
            .try_find_named_within(&content, "Ephemeral")
            .is_some()
    });
    harness.wait("one ChildAdded event", || {
        structure.distinct_count(|event| {
            event.kind == EventKind::Structure(StructureChangeType_ChildAdded.0)
        }) == 1
    });
    let ephemeral = harness.find_named_within(&content, "Ephemeral");
    unsafe { invoke.Invoke() }.expect("invoke the toggle button again");
    harness.wait("the child is removed", || {
        harness
            .try_find_named_within(&content, "Ephemeral")
            .is_none()
    });
    harness.wait("one ChildRemoved event", || {
        structure.distinct_count(|event| {
            event.kind == EventKind::Structure(StructureChangeType_ChildRemoved.0)
        }) == 1
    });

    // 属性：ToggleState 与 Value 各投递一次，值来自新发布。
    properties.clear();
    let flavor = harness.find_named_within(&content, "Flavor");
    let toggle: IUIAutomationTogglePattern =
        pattern(&flavor, UIA_TogglePatternId).expect("the checkbox exposes Toggle");
    unsafe { toggle.Toggle() }.expect("toggle queues one change");
    harness.wait("a ToggleState property event", || {
        properties.distinct_count(|event| {
            event.kind
                == EventKind::Property(
                    UIA_ToggleToggleStatePropertyId.0,
                    EventValue::Integer(ToggleState_On.0),
                )
        }) == 1
    });

    properties.clear();
    let comment = harness.find_named_within(&content, "Comment");
    let value: IUIAutomationValuePattern =
        pattern(&comment, UIA_ValuePatternId).expect("the text input exposes Value");
    unsafe { value.SetValue(&BSTR::from("event text")) }.expect("SetValue queues one replacement");
    harness.wait("a Value property event", || {
        properties.distinct_count(|event| {
            event.kind
                == EventKind::Property(
                    UIA_ValueValuePropertyId.0,
                    EventValue::Text(String::from("event text")),
                )
        }) == 1
    });

    // 选择：排他选择投递一条 ElementSelected 与两个 IsSelected 属性事件。
    selections.clear();
    properties.clear();
    let second = harness.find_named_within(&content, "Second");
    let item: IUIAutomationSelectionItemPattern =
        pattern(&second, UIA_SelectionItemPatternId).expect("Second exposes SelectionItem");
    unsafe { item.Select() }.expect("Select queues one selection");
    harness.wait("one ElementSelected event", || {
        selections.distinct_count(|event| {
            event.kind == EventKind::Automation(UIA_SelectionItem_ElementSelectedEventId.0)
        }) == 1
    });
    harness.wait_with_events("the IsSelected property events", &properties, || {
        properties.distinct_count(|event| {
            matches!(
                event.kind,
                EventKind::Property(id, EventValue::Bool(_))
                    if id == UIA_SelectionItemIsSelectedPropertyId.0
            )
        }) == 2
    });

    // 焦点边界由宿主窗口当前是否前台决定：前台窗口的焦点变化投递事件，
    // 后台窗口抑制。隐藏窗口是否成为前台取决于桌面环境，因此先读取实际的
    // 前台句柄，再按对应分支断言，两个分支都是已提交的 provider 契约。
    focus.clear();
    let toggles_before = state.toggles.load(Ordering::SeqCst);
    let comment = harness.find_named_within(&content, "Comment");
    let foreground = unsafe { GetForegroundWindow() }.0 == harness.hwnd().0;
    unsafe { comment.SetFocus() }.expect("the fragment accepts the queued focus request");
    unsafe { invoke.Invoke() }.expect("invoke a barrier action after the focus request");
    harness.wait("the barrier action ran", || {
        state.toggles.load(Ordering::SeqCst) == toggles_before + 1
    });
    harness.quiet(QUIET_WINDOW);
    if foreground {
        assert!(
            !focus.snapshot().is_empty(),
            "a foreground window raises focus events for the runtime focus change"
        );
    } else {
        assert!(
            focus.snapshot().is_empty(),
            "a background hidden window raises no focus events, got {:?}",
            focus.snapshot()
        );
    }

    // 树失效边界：进程内客户端查询已移除节点返回不可用元素。UIA 核心随后
    // 会让该窗口的根解析退回宿主原生子树，所以这条断言放在所有树读取之后。
    assert!(
        unsafe { ephemeral.CurrentName() }.is_err(),
        "a removed node reports an unavailable element, not stale data"
    );
}

#[test]
fn a_uia_client_reads_the_data_grid_advanced_semantics() {
    let _serial = serial_guard();
    let harness = UiaHarness::open(move |runtime| {
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new(MAIN)
                        .primary()
                        .titled("ZenUI DataGrid")
                        .sized(480, 320),
                    move |_| view! { <DataGridProbe /> },
                )?;
                Ok(())
            })
            .expect("declare the data grid window");
        runtime.show(MAIN).expect("show the data grid window");
    });

    let grid = harness.find_named("Orders");
    assert_eq!(control_type(&grid), UIA_TableControlTypeId.0);
    assert_eq!(
        i32_property(&grid, UIA_GridRowCountPropertyId),
        4,
        "one header row plus three data rows"
    );
    assert_eq!(i32_property(&grid, UIA_GridColumnCountPropertyId), 3);

    let score = harness.find_named("Score");
    assert_eq!(control_type(&score), UIA_HeaderItemControlTypeId.0);
    assert_eq!(i32_property(&score, UIA_GridItemColumnPropertyId), 2);
    assert_eq!(
        bstr_property(&score, UIA_ItemStatusPropertyId),
        "Ascending",
        "the sorted header publishes its direction as ItemStatus"
    );

    let cell = harness.find_named("Blue");
    assert_eq!(control_type(&cell), UIA_DataItemControlTypeId.0);
    assert_eq!(i32_property(&cell, UIA_GridItemColumnPropertyId), 1);

    let body = harness.find_named("Orders rows");
    let scroll: IUIAutomationScrollPattern =
        pattern(&body, UIA_ScrollPatternId).expect("the body exposes Scroll");
    assert!(
        unsafe { scroll.CurrentVerticallyScrollable() }
            .expect("read vertically scrollable")
            .as_bool()
    );

    let items = harness.find_all_control_type(UIA_DataItemControlTypeId.0);
    assert!(
        items
            .iter()
            .any(|item| bool_property(item, UIA_SelectionItemIsSelectedPropertyId)),
        "the selected row exposes SelectionItem state"
    );
    let selection_container = harness
        .descendants()
        .into_iter()
        .find(|element| {
            pattern::<IUIAutomationSelectionPattern>(element, UIA_SelectionPatternId).is_ok()
        })
        .expect("the body content exposes Selection");
    let selection: IUIAutomationSelectionPattern =
        pattern(&selection_container, UIA_SelectionPatternId).expect("selection pattern");
    assert!(
        !unsafe { selection.CurrentCanSelectMultiple() }
            .expect("read CanSelectMultiple")
            .as_bool(),
        "the grid is single-select by default"
    );
}
