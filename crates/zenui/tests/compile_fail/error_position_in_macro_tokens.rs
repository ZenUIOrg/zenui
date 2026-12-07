//! `#[component]` 重写函数体里的宏 token 时保留括号组的 span：宏 token 树里的编译错误
//! 仍然指向出错的位置。

use zenui::prelude::*;

macro_rules! identity {
    ($($tokens:tt)*) => { $($tokens)* };
}

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    identity! { { let _flag = true } }
    view! { <view class="card" /> }
}

#[component]
fn Probe() -> MountResult<MountPlan> {
    identity! { { let _flag = true } }
    view! { <view /> }
}

fn main() {
    let _ = Card::builder().mount();
    let _ = Probe::builder().mount();
}
