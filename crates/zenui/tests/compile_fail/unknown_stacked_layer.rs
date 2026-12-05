use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! { <view class="dark:pressed:bg-accent">"Bad"</view> };
}
