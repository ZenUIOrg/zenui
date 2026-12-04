//! Windows 原生宿主的最小公开 SDK 路径。
//!
//! 只使用 `zenui` 与 `zenui-windows`：声明一个目录窗口、让隐藏宿主首次打开
//! primary、渲染一帧并读取快照与回读像素，然后关闭窗口结束消息循环。场景
//! 不引用 `zenui-demo`、`zenui-render` 或宿主私有 helper。

#![cfg(windows)]
#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_windows::{Host, HostConfig};

const WINDOW: &str = "conformance";

#[test]
fn a_hidden_host_renders_the_public_sdk_view() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(WINDOW).primary().sized(320, 240),
                |_window| {
                    view! {
                        <view role="main">
                            <text aria:label="greeting">"conformance"</text>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare the conformance window");

    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open a hidden host");

    host.render().expect("render the first frame");
    let snapshot = host.presentation(WINDOW).expect("a published snapshot");
    let greeting = snapshot.find_label("greeting").expect("the labelled text");
    assert_eq!(greeting.text(), "conformance");

    let frame = host.read_frame(WINDOW).expect("read back the frame");
    assert!(frame.width() > 0 && frame.height() > 0);
    assert_eq!(
        frame.pixels().len(),
        (frame.width() * frame.height() * 4) as usize
    );

    host.request_close(WINDOW).expect("post the close");
    host.run().expect("the last close ends the loop");
}
