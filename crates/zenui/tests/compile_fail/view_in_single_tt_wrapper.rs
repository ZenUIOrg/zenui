use zenui::prelude::*;

macro_rules! wrap {
    ($view:tt) => { view! $view };
}

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    wrap! { { <view class="card" /> } }
}

fn main() {
    let _ = Card::builder().mount();
}
