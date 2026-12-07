use zenui::prelude::*;

macro_rules! discard_expr {
    ($($tokens:tt)*) => {};
}

#[component]
fn Card() -> MountResult<MountPlan> {
    #[cfg_attr(any(), discard_expr! { css! { .ghost { color: red; } } })]
    let _flag = true;
    view! { <view class="flex" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
