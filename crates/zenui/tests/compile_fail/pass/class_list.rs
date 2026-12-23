#![allow(unused_braces)]

//! `class` 位置接受 Tailwind 字面量、`Sheet`（`recipe!`）、`ClassInput` 与动态字符串源。

use zenui::prelude::*;

#[component]
fn Probe(#[optional] class: ClassInput) -> MountResult<MountPlan> {
    let base = recipe!("bg-primary rounded-md");
    let part = PartContext::new().sheet(base).class_input(class);
    view! { <view part={part} /> }
}

fn build() -> MountResult<MountPlan> {
    let caller = once("p-2");
    view! {
        <view>
            <Probe class="bg-surface" />
            <Probe />
            <view class={caller} />
        </view>
    }
}

fn main() {
    let _ = build;
}
