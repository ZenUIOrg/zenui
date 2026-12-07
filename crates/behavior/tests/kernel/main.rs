//! 行为层集成 harness：状态机与类型化命令的跨 crate 用例入口。
//!
//! 纯状态机单元测试留在 `zenui-behavior` crate 内；这里验证行为层经显式宏根
//! 挂载到 runtime，不依赖 facade 或宿主。按控件族拆分时仍留在 behavior 层预算内。

#![allow(unused_braces)]

mod action;
mod announce;
mod clock;
mod controlled;
mod controller;
mod field;
mod host;
mod live;
mod owner;
mod pressable;
mod support;
mod transitions;

use zenui_macro::view;
use zenui_runtime::Runtime;

#[test]
fn the_behavior_layer_mounts_through_the_internal_macro_root() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                root = ::zenui_runtime;
                <view>
                    <text>"behavior"</text>
                </view>
            }
        })
        .expect("mount");
    assert_eq!(runtime.texts(), vec!["behavior"]);
}
