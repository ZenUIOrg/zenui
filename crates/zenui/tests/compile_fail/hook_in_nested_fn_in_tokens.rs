use zenui::prelude::*;

macro_rules! identity {
    ($($tokens:tt)*) => { $($tokens)* };
}

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    identity! {
        fn helper() -> MountResult<MountPlan> {
            view! { <view class="card" /> }
        }
    }
    view! { <view>{Children::from(helper)}</view> }
}

fn main() {
    let _ = Card::builder().mount();
}
