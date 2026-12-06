use zenui::prelude::*;

macro_rules! discard {
    ($($tokens:tt)*) => {};
}

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    discard! { css! { .hidden { color: red; } } }
    view! { <view class="card" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
