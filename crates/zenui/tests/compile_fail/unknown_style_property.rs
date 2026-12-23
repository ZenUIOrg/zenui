use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! { <view style:not-a-css-prop="1px">"Add"</view> };
}
