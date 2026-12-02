use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! { <view class="@sm:container">"Bad"</view> };
}
