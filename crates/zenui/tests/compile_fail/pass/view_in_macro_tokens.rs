#![allow(unused_braces)]

//! 其它宏 token 里的 `view!` 与外层模板属于同一个组件作用域：组件的 `css!`
//! 声明的 hook 在里面同样可用。

use zenui::prelude::*;

macro_rules! plan {
    ($($tokens:tt)*) => { $($tokens)* };
}

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    plan! { view! { <view class="card" /> } }
}

fn main() {
    let _ = Card::builder().mount();
}
