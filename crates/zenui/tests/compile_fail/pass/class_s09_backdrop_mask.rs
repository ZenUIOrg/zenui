use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="backdrop-blur-md mask-t-from-50%" />
    };
    let _: MountResult<MountPlan> = view! {
        <view style="backdrop-filter: blur(4px); mask-image: linear-gradient(black, transparent)" />
    };
}
