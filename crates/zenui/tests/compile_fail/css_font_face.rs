use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { @font-face { font-family: Zen; } }
    view! { <view /> }
}

fn main() {
    let _ = Card::builder().mount();
}
