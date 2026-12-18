use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! {
        .card::before { content: "*"; color: #ef4444; }
        .card::after { content: ""; }
    }
    view! { <view class="card" /> }
}

fn main() {
    let _ = Card::builder().mount();
}
