#![allow(unused_braces)]

//! `class` 位置接受字面量与能转成 `ClassList` 的类型化表达式。
//!
//! 字面量在展开期按封闭词表校验；表达式位置只接受 `ClassList`、
//! `&'static [StyleDeclaration]` 与 `Vec<StyleDeclaration>`，字符串仍然不是
//! class 入口。组件通过 `#[optional] class: ClassList` 接收调用方 class。

use zenui::prelude::*;
use zenui::view::ClassList;

#[component]
fn Probe(#[optional] class: ClassList) -> MountResult<MountPlan> {
    let mut classes =
        ClassList::from_vec(zenui::style::parse_class_literal("bg-accent").expect("recipe"));
    classes.extend(class);
    view! { <view class={classes} /> }
}

fn build() -> MountResult<MountPlan> {
    let caller = ClassList::from_vec(zenui::style::parse_class_literal("p-2").expect("caller"));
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
