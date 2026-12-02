#![cfg(windows)]
#![allow(unused_braces)]

//! 自动化 UIA client harness：用系统 UIA 客户端读取已发布窗口的根元素。
//!
//! 这不是 provider 单元测试：client 通过 `IUIAutomation::ElementFromHandle`
//! 让 UIA 核心向宿主发送 `WM_GETOBJECT`，再读取控件类型、名称与原生句柄。
//! 真实 Narrator、Inspect 与 Accessibility Insights 仍是人工验收；本目标只
//! 证明进程内 UIA client 能按客户端协议读取已发布树。隐藏窗口共享显示与
//! 合成资源，因此与 GPU/UIA 用例一起串行执行。

// `zenui-macro` 展开使用 `::zenui::…` 绝对路径；把 runtime 暴露为 `zenui`。
extern crate zenui_runtime as zenui;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, TreeScope_Descendants,
    UIA_AcceleratorKeyPropertyId, UIA_AccessKeyPropertyId, UIA_ButtonControlTypeId,
    UIA_DataItemControlTypeId, UIA_ExpandCollapseExpandCollapseStatePropertyId,
    UIA_GridColumnCountPropertyId, UIA_GridItemColumnPropertyId, UIA_GridItemColumnSpanPropertyId,
    UIA_GridItemRowPropertyId, UIA_GridItemRowSpanPropertyId, UIA_GridRowCountPropertyId,
    UIA_HeaderItemControlTypeId, UIA_IsDialogPropertyId, UIA_LevelPropertyId,
    UIA_LiveSettingPropertyId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_PROPERTY_ID,
    UIA_PaneControlTypeId, UIA_PositionInSetPropertyId, UIA_SelectionItemIsSelectedPropertyId,
    UIA_SizeOfSetPropertyId, UIA_TableControlTypeId, UIA_TableRowOrColumnMajorPropertyId,
    UIA_ToolTipControlTypeId, UIA_TreeItemControlTypeId, UIA_WindowControlTypeId,
    UIA_WindowIsModalPropertyId, UIA_WindowIsTopmostPropertyId,
};
use zenui_demo::open_todo_window;
use zenui_macro::{component, view};
use zenui_runtime::Runtime;
use zenui_runtime::prelude::*;
use zenui_windows::{Host, HostConfig};

#[test]
fn a_uia_client_reads_the_published_root_element() {
    // 宿主的窗口过程只在消息泵期间安装宿主指针；泵在独立线程上运行，
    // UIA 核心才能跨线程投递 WM_GETOBJECT 并等待同步应答。
    let (hwnd_tx, hwnd_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let pump = std::thread::spawn(move || {
        let mut runtime = Runtime::new();
        open_todo_window(&mut runtime).expect("declare and open the todo window");
        let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
        host.pump().expect("process the first frame");
        let hwnd = host.hwnd("main").expect("the primary window exists");
        hwnd_tx.send(hwnd.0 as isize).expect("send the host window");
        while stop_rx.try_recv().is_err() {
            host.pump().expect("pump the host window");
            std::thread::sleep(Duration::from_millis(1));
        }
    });

    let hwnd = HWND(hwnd_rx.recv().expect("receive the host window") as *mut std::ffi::c_void);
    // UIA client 需要 STA；初始化一次，测试结束后释放。
    unsafe { OleInitialize(None) }.expect("initialize OLE for the UIA client");
    let result = catch_unwind(AssertUnwindSafe(|| run(hwnd)));
    unsafe { OleUninitialize() };
    let _ = stop_tx.send(());
    pump.join().expect("the host pump thread exits cleanly");
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}

fn run(hwnd: HWND) {
    // 安全：CUIAutomation 是进程内 COM 服务器，CLSCTX_INPROC_SERVER 不启动外部进程。
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .expect("create the UIA client");
    // 安全：ElementFromHandle 只读取窗口的辅助功能根；隐藏窗口仍需消息泵应答。
    let element =
        unsafe { automation.ElementFromHandle(hwnd) }.expect("UIA resolves the published window");

    // 安全：Current* 属性只读取根元素快照。
    let control_type = unsafe { element.CurrentControlType() }.expect("read the control type");
    assert_eq!(
        control_type.0, UIA_WindowControlTypeId.0,
        "the root element reports the window control type"
    );

    // 安全：属性读取只访问已发布树。
    let name = unsafe { element.CurrentName() }.expect("read the window name");
    assert_eq!(
        name.to_string(),
        "ZenUI Todo",
        "the root element reads the published window name"
    );

    // 安全：属性读取只访问已发布树。
    let native = unsafe { element.CurrentNativeWindowHandle() }.expect("read the native handle");
    assert_eq!(
        native.0, hwnd.0,
        "the root element reports its native window handle"
    );
}

#[test]
fn a_uia_client_reads_overlay_dialog_live_menu_and_tooltip_contracts() {
    let (hwnd_tx, hwnd_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let pump = std::thread::spawn(move || {
        let mut runtime = Runtime::new();
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new("main")
                        .primary()
                        .titled("ZenUI Overlays")
                        .sized(480, 360),
                    |_| view! { <OverlayClientProbe /> },
                )?;
                Ok(())
            })
            .expect("declare the overlay window");
        runtime.show("main").expect("show the overlay window");
        let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
        host.pump().expect("process the first frame");
        let hwnd = host.hwnd("main").expect("the overlay window exists");
        hwnd_tx.send(hwnd.0 as isize).expect("send the host window");
        while stop_rx.try_recv().is_err() {
            host.pump().expect("pump the host window");
            std::thread::sleep(Duration::from_millis(1));
        }
    });

    let hwnd = HWND(hwnd_rx.recv().expect("receive the host window") as *mut std::ffi::c_void);
    // UIA client 需要 STA；初始化一次，测试结束后释放。
    unsafe { OleInitialize(None) }.expect("initialize OLE for the UIA client");
    let result = catch_unwind(AssertUnwindSafe(|| run_overlays(hwnd)));
    unsafe { OleUninitialize() };
    let _ = stop_tx.send(());
    pump.join().expect("the host pump thread exits cleanly");
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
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

fn run_overlays(hwnd: HWND) {
    // 安全：CUIAutomation 是进程内 COM 服务器，CLSCTX_INPROC_SERVER 不启动外部进程。
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .expect("create the UIA client");
    // 安全：ElementFromHandle 只读取窗口的辅助功能根；隐藏窗口仍需消息泵应答。
    let root =
        unsafe { automation.ElementFromHandle(hwnd) }.expect("UIA resolves the published window");
    assert_eq!(
        unsafe { root.CurrentControlType() }.expect("root type").0,
        UIA_WindowControlTypeId.0
    );

    let dialog = find_named(&automation, &root, "Confirm delete");
    assert_eq!(
        unsafe { dialog.CurrentControlType() }
            .expect("dialog type")
            .0,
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
    let background_dialog = find_named(&automation, &root, "Background dialog");
    assert!(bool_property(&background_dialog, UIA_IsDialogPropertyId));
    assert!(
        !bool_property(&background_dialog, UIA_WindowIsModalPropertyId),
        "a non-modal dialog reports IsModal=false"
    );
    assert!(
        !bool_property(&background_dialog, UIA_WindowIsTopmostPropertyId),
        "a dialog outside the topmost modal scope is not topmost"
    );

    let menu = find_named(&automation, &root, "Actions");
    assert_eq!(
        unsafe { menu.CurrentControlType() }.expect("menu type").0,
        UIA_MenuControlTypeId.0
    );
    let more = find_named(&automation, &root, "More");
    assert_eq!(
        unsafe { more.CurrentControlType() }
            .expect("menu item type")
            .0,
        UIA_MenuItemControlTypeId.0
    );
    assert_eq!(
        i32_property(&more, UIA_ExpandCollapseExpandCollapseStatePropertyId),
        0,
        "the submenu item reports collapsed"
    );
    let open = find_named(&automation, &root, "Open");
    assert!(
        bool_property(&open, UIA_SelectionItemIsSelectedPropertyId),
        "the menu item exposes the committed selection state"
    );

    let tip = find_named(&automation, &root, "Tip text");
    assert_eq!(
        unsafe { tip.CurrentControlType() }.expect("tip type").0,
        UIA_ToolTipControlTypeId.0
    );

    let status = find_named(&automation, &root, "Saved 2 items");
    assert_eq!(
        i32_property(&status, UIA_LiveSettingPropertyId),
        1,
        "role=status reads as polite"
    );
    let alert = find_named(&automation, &root, "Connection lost");
    assert_eq!(
        i32_property(&alert, UIA_LiveSettingPropertyId),
        2,
        "role=alert reads as assertive"
    );

    // 按钮仍以标准 Invoke 目标出现；证明 overlay 契约没有改变基础映射。
    let delete = find_named(&automation, &root, "Delete");
    assert_eq!(
        unsafe { delete.CurrentControlType() }
            .expect("button type")
            .0,
        UIA_ButtonControlTypeId.0
    );
}

fn find_named(
    automation: &IUIAutomation,
    root: &IUIAutomationElement,
    name: &str,
) -> IUIAutomationElement {
    let condition = unsafe { automation.CreateTrueCondition() }.expect("true condition");
    let elements =
        unsafe { root.FindAll(TreeScope_Descendants, &condition) }.expect("descendant elements");
    let length = unsafe { elements.Length() }.expect("element count");
    for index in 0..length {
        let element = unsafe { elements.GetElement(index) }.expect("element");
        if unsafe { element.CurrentName() }
            .map(|value| value.to_string())
            .unwrap_or_default()
            == name
        {
            return element;
        }
    }
    panic!("the UIA client finds a descendant named {name}");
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
    let (hwnd_tx, hwnd_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let pump = std::thread::spawn(move || {
        let mut runtime = Runtime::new();
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new("main")
                        .primary()
                        .titled("ZenUI Access Keys")
                        .sized(320, 160),
                    |_| view! { <AccessKeyClientProbe /> },
                )?;
                Ok(())
            })
            .expect("declare the access key window");
        runtime.show("main").expect("show the access key window");
        let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
        host.pump().expect("process the first frame");
        let hwnd = host.hwnd("main").expect("the access key window exists");
        hwnd_tx.send(hwnd.0 as isize).expect("send the host window");
        while stop_rx.try_recv().is_err() {
            host.pump().expect("pump the host window");
            std::thread::sleep(Duration::from_millis(1));
        }
    });

    let hwnd = HWND(hwnd_rx.recv().expect("receive the host window") as *mut std::ffi::c_void);
    // UIA client 需要 STA；初始化一次，测试结束后释放。
    unsafe { OleInitialize(None) }.expect("initialize OLE for the UIA client");
    let result = catch_unwind(AssertUnwindSafe(|| run_access_key(hwnd)));
    unsafe { OleUninitialize() };
    let _ = stop_tx.send(());
    pump.join().expect("the host pump thread exits cleanly");
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}

fn run_access_key(hwnd: HWND) {
    // 安全：CUIAutomation 是进程内 COM 服务器，CLSCTX_INPROC_SERVER 不启动外部进程。
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .expect("create the UIA client");
    // 安全：ElementFromHandle 只读取窗口的辅助功能根；隐藏窗口仍需消息泵应答。
    let root =
        unsafe { automation.ElementFromHandle(hwnd) }.expect("UIA resolves the published window");
    let save = find_named(&automation, &root, "Save");
    assert_eq!(bstr_property(&save, UIA_AccessKeyPropertyId), "Alt+S");
    assert_eq!(
        bstr_property(&save, UIA_AcceleratorKeyPropertyId),
        "Alt+S",
        "ZenUI access keys report the same Alt combination for both properties"
    );
}

fn bstr_property(element: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> String {
    let variant = unsafe { element.GetCurrentPropertyValue(id) }.expect("text property");
    // 安全：provider 把文本属性返回为 VT_BSTR，由这个 VARIANT 持有。
    unsafe { &variant.Anonymous.Anonymous.Anonymous.bstrVal }.to_string()
}

fn bool_property(element: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> bool {
    let variant = unsafe { element.GetCurrentPropertyValue(id) }.expect("boolean property");
    // 安全：provider 把布尔属性返回为 VT_BOOL。
    unsafe { variant.Anonymous.Anonymous.Anonymous.boolVal }.0 != 0
}

fn i32_property(element: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> i32 {
    let variant = unsafe { element.GetCurrentPropertyValue(id) }.expect("integer property");
    // 安全：provider 把 LiveSetting 返回为 VT_I4。
    unsafe { variant.Anonymous.Anonymous.Anonymous.lVal }
}

#[test]
fn a_uia_client_reads_grid_table_and_tree_structure_properties() {
    let (hwnd_tx, hwnd_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let pump = std::thread::spawn(move || {
        let mut runtime = Runtime::new();
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new("main")
                        .primary()
                        .titled("ZenUI Structures")
                        .sized(480, 360),
                    |_| view! { <StructureClientProbe /> },
                )?;
                Ok(())
            })
            .expect("declare the structure window");
        runtime.show("main").expect("show the structure window");
        let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
        host.pump().expect("process the first frame");
        let hwnd = host.hwnd("main").expect("the structure window exists");
        hwnd_tx.send(hwnd.0 as isize).expect("send the host window");
        while stop_rx.try_recv().is_err() {
            host.pump().expect("pump the host window");
            std::thread::sleep(Duration::from_millis(1));
        }
    });

    let hwnd = HWND(hwnd_rx.recv().expect("receive the host window") as *mut std::ffi::c_void);
    // UIA client 需要 STA；初始化一次，测试结束后释放。
    unsafe { OleInitialize(None) }.expect("initialize OLE for the UIA client");
    let result = catch_unwind(AssertUnwindSafe(|| run_structures(hwnd)));
    unsafe { OleUninitialize() };
    let _ = stop_tx.send(());
    pump.join().expect("the host pump thread exits cleanly");
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}

#[component]
fn StructureClientProbe() -> MountResult<MountPlan> {
    view! {
        <view role="main">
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

fn run_structures(hwnd: HWND) {
    // 安全：CUIAutomation 是进程内 COM 服务器，CLSCTX_INPROC_SERVER 不启动外部进程。
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .expect("create the UIA client");
    // 安全：ElementFromHandle 只读取窗口的辅助功能根；隐藏窗口仍需消息泵应答。
    let root =
        unsafe { automation.ElementFromHandle(hwnd) }.expect("UIA resolves the published window");

    let table = find_named(&automation, &root, "Scores table");
    assert_eq!(
        unsafe { table.CurrentControlType() }.expect("table type").0,
        UIA_TableControlTypeId.0
    );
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

    let header = find_named(&automation, &root, "Player");
    assert_eq!(
        unsafe { header.CurrentControlType() }
            .expect("header type")
            .0,
        UIA_HeaderItemControlTypeId.0,
        "header cells use the HeaderItem control type"
    );
    let cell = find_named(&automation, &root, "Ada points");
    assert_eq!(
        unsafe { cell.CurrentControlType() }.expect("cell type").0,
        UIA_DataItemControlTypeId.0
    );
    assert_eq!(i32_property(&cell, UIA_GridItemRowPropertyId), 1);
    assert_eq!(i32_property(&cell, UIA_GridItemColumnPropertyId), 1);
    assert_eq!(i32_property(&cell, UIA_GridItemRowSpanPropertyId), 1);
    assert_eq!(i32_property(&cell, UIA_GridItemColumnSpanPropertyId), 1);

    let src = find_named(&automation, &root, "src");
    assert_eq!(
        unsafe { src.CurrentControlType() }.expect("src type").0,
        UIA_TreeItemControlTypeId.0
    );
    assert_eq!(i32_property(&src, UIA_LevelPropertyId), 1);
    assert_eq!(i32_property(&src, UIA_PositionInSetPropertyId), 1);
    assert_eq!(i32_property(&src, UIA_SizeOfSetPropertyId), 2);
    assert_eq!(
        i32_property(&src, UIA_ExpandCollapseExpandCollapseStatePropertyId),
        0,
        "the tree item reports its committed collapsed state"
    );
    let nested = find_named(&automation, &root, "main.rs");
    assert_eq!(i32_property(&nested, UIA_LevelPropertyId), 2);
    assert_eq!(i32_property(&nested, UIA_PositionInSetPropertyId), 1);
    assert_eq!(i32_property(&nested, UIA_SizeOfSetPropertyId), 1);
    let readme = find_named(&automation, &root, "README");
    assert!(
        !bool_property(&readme, UIA_SelectionItemIsSelectedPropertyId),
        "the client reads the committed tree selection state"
    );
}
