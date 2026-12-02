use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! { <view class="xxl:flex-row">"Bad"</view> };
}
