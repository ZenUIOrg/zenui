use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! { <view class="hover:md:flex-row">"Bad"</view> };
}
