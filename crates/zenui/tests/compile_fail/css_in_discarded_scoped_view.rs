use zenui::prelude::*;

macro_rules! discard {
    ($($tokens:tt)*) => {};
}

macro_rules! discard_expr {
    ($($tokens:tt)*) => {};
}

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    discard! {
        view! { <view class="card" on:click={|| discard_expr! { css! { .hidden { color: red; } } }} /> }
    }
}

fn main() {
    let _ = Card::builder().mount();
}
