//! 属性 token 树里的 `view!` 拿到组件的作用域表；不含 `css!` 的属性不受影响。

use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    #[cfg_attr(any(), trace(view! { <view class="card" /> }))]
    let _flag = true;
    #[allow(unused_variables)]
    let _other = 1;
    view! { <view class="card" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
