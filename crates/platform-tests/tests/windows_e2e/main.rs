//! 真实 Windows 宿主的公开 API E2E。
//!
//! 这里只验证平台适配层：HWND 创建、消息泵、快照发布与重复 pump。输入、
//! 场景与无障碍语义由 `zenui-test` 覆盖，不在本 crate 重复。
//!
//! 隐藏窗口仍需要可用的 DX12 适配器；CI 使用 WARP 回退。用例串行执行，
#![cfg(windows)]

use zenui::Runtime;
use zenui_demo::open_todo_window;
use zenui_windows::{Host, HostConfig};

#[test]
fn the_public_host_opens_a_hidden_window_and_publishes_a_snapshot() {
    let mut runtime = Runtime::new();
    open_todo_window(&mut runtime).expect("declare and open the todo window");

    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the hidden host");
    host.pump().expect("pump the first messages");
    let snapshot = host
        .presentation("main")
        .expect("the primary window publishes a snapshot");
    assert!(
        snapshot
            .elements()
            .any(|element| element.label() == Some("What needs to be done?")),
        "the draft input is in the published snapshot"
    );
    assert!(
        snapshot.find_label("Add task").is_some(),
        "the submit form is in the published snapshot"
    );

    host.pump().expect("pump again");
    assert!(
        host.presentation("main").is_ok(),
        "repeated pumps keep the window publishable"
    );
}
