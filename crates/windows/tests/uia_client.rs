#![cfg(windows)]

//! 自动化 UIA client harness：用系统 UIA 客户端读取已发布窗口的根元素。
//!
//! 这不是 provider 单元测试：client 通过 `IUIAutomation::ElementFromHandle`
//! 让 UIA 核心向宿主发送 `WM_GETOBJECT`，再读取控件类型、名称与原生句柄。
//! 真实 Narrator、Inspect 与 Accessibility Insights 仍是人工验收；本目标只
//! 证明进程内 UIA client 能按客户端协议读取已发布树。隐藏窗口共享显示与
//! 合成资源，因此与 GPU/UIA 用例一起串行执行。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, UIA_WindowControlTypeId};
use zenui_demo::open_todo_window;
use zenui_runtime::Runtime;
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
