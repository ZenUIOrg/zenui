use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="dark:hover:focus:active:disabled:bg-accent">"Bad"</view>
    };
}
