use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="grid grid-cols-3 grid-rows-2 gap-x-2 gap-y-4 col-span-2 row-span-full">
            "Tracks"
        </view>
        <view class="grid grid-cols-[auto] grid-rows-[min-content] auto-cols-fr auto-rows-min grid-flow-row-dense">
            "Implicit"
        </view>
        <view class="grid grid-cols-none grid-rows-[max-content] grid-flow-col auto-cols-max">
            "Fixed"
        </view>
        <view class="flex flex-row">
            "Flex"
        </view>
    };
}
