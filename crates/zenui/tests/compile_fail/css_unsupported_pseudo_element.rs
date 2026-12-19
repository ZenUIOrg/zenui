use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! {
        .card::first-line { color: red; }
    }
    view! { <view class="card" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
