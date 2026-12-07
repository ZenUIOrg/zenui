use zenui::prelude::*;

macro_rules! identity {
    ($($tokens:tt)*) => { $($tokens)* };
}

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    identity! {
        macro_rules! plan {
            () => { view! { <view class="card" /> } };
        }
    }
    plan!()
}

fn main() {
    let _ = Card::builder().mount();
}
