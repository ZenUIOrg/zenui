use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    #[cfg(any())]
    r#css! { .ghost { color: red; } }
    view! { <view class="flex" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
