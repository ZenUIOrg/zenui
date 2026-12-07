#![deny(dead_code)]

//! 带 `css!` 但没有 `view!` 的组件：生成的 `static` 作用域表不被引用，组件不
//! 因此报 dead_code。

use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    Ok(MountPlan::new(Vec::new()))
}

fn main() {
    let _ = Card::builder().mount();
}
