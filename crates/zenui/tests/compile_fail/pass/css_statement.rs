//! 不带属性的 `css!` 语句照常工作：hook 声明进作用域表，`view!` 用它。

use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    view! { <view class="card" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
