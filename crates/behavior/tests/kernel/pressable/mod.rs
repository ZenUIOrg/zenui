//! 可按下行为集成用例：实例隔离、owner 生命周期与 click/tap 路由。
//!
//! 纯状态机单元测试留在 `zenui-behavior` crate 内；这里验证行为经显式宏根
//! 挂载到 runtime，并与运行时 click/tap 路由、ElementRef 焦点与指针捕获
//! 协作。用例完全 headless，不依赖窗口或 GPU。behavior 层的顶层测试目标
//! 预算由 kernel/locale/selection 占满，因此本组用例随 kernel harness 一起
//! 编译，不新增顶层目标。

#![allow(unused_braces)]

mod matrix;
mod routing;
mod support;

use zenui_macro::view;
use zenui_runtime::Runtime;

#[test]
fn the_pressable_harness_mounts_through_the_internal_macro_root() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                root = ::zenui_runtime;
                <view><text>"pressable"</text></view>
            }
        })
        .expect("mount");
    assert_eq!(runtime.texts(), vec!["pressable"]);
}
