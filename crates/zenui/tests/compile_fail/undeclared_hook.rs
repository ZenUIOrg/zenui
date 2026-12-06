use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    view! { <view class="card typo" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
