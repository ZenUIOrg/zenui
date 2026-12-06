use zenui::prelude::*;

macro_rules! discard {
    ($($tokens:tt)*) => {};
}

#[component]
fn Card() -> MountResult<MountPlan> {
    discard! {
        fn helper() -> MountResult<MountPlan> {
            css! { .hidden { color: red; } }
            view! { <view class="flex" /> }
        }
    }
    view! { <view class="flex" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
