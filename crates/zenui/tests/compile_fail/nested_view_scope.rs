use zenui::prelude::*;

#[component]
fn Card() -> MountResult<MountPlan> {
    css! { .card { color: red; } }
    view! {
        <view class="card">
            <Show when={true} fallback={|| view! { scope = OTHER; <view /> }} />
        </view>
    }
}

fn main() {
    let _ = Card::builder().mount();
}
