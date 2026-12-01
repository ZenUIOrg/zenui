use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="hover:overflow-hidden">"Bad"</view>
    };
}
