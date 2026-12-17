use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view style="width: 100px" style:height={once(px(20.0))} />
    };
}
