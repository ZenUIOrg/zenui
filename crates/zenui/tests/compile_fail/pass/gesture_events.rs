//! 手势事件在公开 facade 上编译：typed payload 与零参数形式共用同一组
//! `GestureEvent` 槽位，宏按事件名选择构造器。

use zenui::prelude::*;

fn typed_handlers() -> MountResult<MountPlan> {
    view! {
        <view
            on:tap={move |event: &mut GestureEvent| {
                let _ = (event.kind(), event.translation(), event.scale(), event.rotation());
            }}
            on:longpress={move |_event: &mut GestureEvent| {}}
            on:panstart={move |_event: &mut GestureEvent| {}}
            on:panmove={move |_event: &mut GestureEvent| {}}
            on:panend={move |_event: &mut GestureEvent| {}}
            on:pancancel={move |_event: &mut GestureEvent| {}}
            on:pinchstart={move |_event: &mut GestureEvent| {}}
            on:pinchmove={move |_event: &mut GestureEvent| {}}
            on:pinchend={move |_event: &mut GestureEvent| {}}
            on:pinchcancel={move |_event: &mut GestureEvent| {}}
        >"Gestures"</view>
    }
}

fn zero_argument_handlers() -> MountResult<MountPlan> {
    view! {
        <view
            on:tap={|| {}}
            on:panmove={|| {}}
            on:pinchstart={|| {}}
        >"Gestures"</view>
    }
}

fn main() {
    let _ = (typed_handlers, zero_argument_handlers);
}
