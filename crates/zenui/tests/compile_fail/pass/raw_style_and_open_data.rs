//! S01 原始 `style="..."`、开放 `data:*` 与动态 `class={expr}` 入口编译与挂载通过验证。

#![allow(unused_braces)]

use zenui::prelude::*;

fn main() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let active = signal(true);
            let row_id = signal("r-1".to_owned());
            let cls = signal("p-4 bg-[#ff0000]".to_owned());
            view! {
                <view
                    style="padding: 8px; color: red !important"
                    data:state="open"
                    data:row-id={row_id}
                    data:active={active}
                    class={cls}
                >
                    <view class={|| if active.get() { "flex p-2".to_owned() } else { "hidden".to_owned() }} />
                    <view class={once("p-[10px]".to_owned())} />
                </view>
            }
        })
        .expect("raw style, open data:*, and dynamic class mount");
}
