use zenui::prelude::*;

macro_rules! discard {
    ($($tokens:tt)*) => {};
}

#[component]
fn Card() -> MountResult<MountPlan> {
    discard! {
        macro_rules! m {
            () => { css! { .hidden { color: red; } } };
        }
    }
    view! { <view class="flex" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
