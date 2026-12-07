use zenui::prelude::*;

macro_rules! emit {
    () => {
        css! { .ghost { color: red; } }
    };
}

#[component]
fn Card() -> MountResult<MountPlan> {
    emit!();
    view! { <view class="flex" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
