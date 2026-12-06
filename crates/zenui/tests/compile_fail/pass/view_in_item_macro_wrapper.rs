#![allow(unused_braces)]

//! 作用域注入是文本级的：item 位置的宏调用在 token 层看不出它展开成什么，
//! 它捕获的 token 里的 `view!` 拿到组件的作用域表。

use zenui::prelude::*;

macro_rules! identity {
    ($($tokens:tt)*) => { $($tokens)* };
}

macro_rules! item {
    ($($tokens:tt)*) => {
        fn helper() -> MountResult<MountPlan> { $($tokens)* }
    };
}

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    identity! { item! { view! { <view class="card" /> } } }
    view! { <view>{Children::from(helper)}</view> }
}

fn main() {
    let _ = Card::builder().mount();
}
