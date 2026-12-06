use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; &:hover { color: blue; } } }
    view! { <view class="card" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
