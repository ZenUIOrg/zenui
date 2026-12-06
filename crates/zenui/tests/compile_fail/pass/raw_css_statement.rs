//! `r#css!` 与 `r#view!` 是同一个宏：语句照样被收集，视图照样拿到作用域表。

use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    r#css! { .card { color: red; } }
    r#view! { <view class="card" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
