use zenui::prelude::*;

fn main() {
    let count = 42_i32;
    let _: MountResult<MountPlan> = view! { <view style:width={count}>"Add"</view> };
}
