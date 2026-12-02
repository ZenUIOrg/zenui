//! 组件层公共入口 harness：只经 `zenui::ui` 与 facade 宏挂载组件。
//!
//! 组件实现留在内部 `zenui-ui` crate；它的公共规范路径只有 facade 的
//! `zenui::ui`，因此组件 API 测试放在 facade crate，避免
//! `ui -> zenui-test -> facade -> ui` 的 dev 依赖环。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::ui::Label;

#[test]
fn label_mounts_through_the_public_component_path() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <view>
                    <Label text="ui" />
                </view>
            }
        })
        .expect("mount");
    assert_eq!(runtime.texts(), vec!["ui"]);
}

#[test]
fn the_behavior_layer_stays_below_the_component_path() {
    // 行为层没有独立公共入口；路径只经 `zenui::ui::behavior` 暴露。
    use zenui::ui::behavior as _;

    let mut runtime = Runtime::new();
    runtime
        .mount(|| view! { <Label text="nested" /> })
        .expect("mount");
    assert_eq!(runtime.texts(), vec!["nested"]);
}
