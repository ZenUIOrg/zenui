use zenui::prelude::*;

macro_rules! discard_expr {
    ($($tokens:tt)*) => {};
}

#[component]
fn Card() -> MountResult<MountPlan> {
    view! { <view on:click={|| discard_expr! { css! { .hidden { color: red; } } }} /> }
}

fn main() {
    let _ = Card::builder().mount();
}
