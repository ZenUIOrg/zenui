use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    let _sheet = css! { .card { color: red; } };
    view! { <view /> }
}

fn main() {
    let _ = Card::builder().mount();
}
