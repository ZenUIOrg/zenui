use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    fn helper() -> MountResult<MountPlan> {
        view! { <view class="card" /> }
    }
    view! { <view>{Children::from(helper)}</view> }
}

fn main() {
    let _ = Card::builder().mount();
}
