use zenui::prelude::*;

macro_rules! discard_expr {
    ($($tokens:tt)*) => {};
}

#[component]
fn Card() -> MountResult<MountPlan> {
    view! {
        <view>{|| {
            #[cfg(any())]
            discard_expr! { css! { .ghost { color: red; } } }
        }}</view>
    }
}

fn main() {
    let _ = Card::builder().mount();
}
