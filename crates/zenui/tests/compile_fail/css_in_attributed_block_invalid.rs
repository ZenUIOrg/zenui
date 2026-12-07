use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    #[cfg(any())]
    {
        css! { .ghost { color: red; &:hover { color: blue; } } }
    }
    view! { <view class="flex" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
