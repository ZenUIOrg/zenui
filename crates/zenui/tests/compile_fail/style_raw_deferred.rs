use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view style="will-change: transform" />
    };
}
