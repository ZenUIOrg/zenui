//! `r#root` 与 `root`、`r#scope` 与 `scope` 各是同一个名字。

use zenui::prelude::*;

static SHEET: zenui::style::cascade::Sheet = zenui::style::cascade::Sheet::scope(&["card"]);

#[component(r#root = ::zenui)]
fn Card() -> MountResult<MountPlan> {
    r#view! { r#scope = SHEET; <view class="card" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
