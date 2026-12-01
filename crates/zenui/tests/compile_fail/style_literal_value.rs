use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! { <view style:height="tall">"Add"</view> };
    let _: MountResult<MountPlan> = view! { <view style:opacity=50>"Add"</view> };
    let _: MountResult<MountPlan> = view! { <view style:color="red">"Add"</view> };
}
