use zenui::prelude::*;

macro_rules! discard {
    ($($tokens:tt)*) => {};
}

#[component]
fn Card() -> MountResult<MountPlan> {
    discard! {
        #[cfg_attr(any(), discard! { css! { .ghost { color: red; } } })]
        ()
    }
    view! { <view class="flex" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
