use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="absolute top-9 aspect-ultrawide inset-axis-2">"Bad"</view>
    };
}
