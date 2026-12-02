#![allow(unused_braces)]

use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="container">
            <view class="container-size">
                <view class="flex-col sm:flex-row md:flex-row lg:flex-row xl:flex-row" />
                <view class="h-sm:flex-row h-md:flex-row h-lg:flex-row h-xl:flex-row" />
                <view class="@sm:flex-row @md:flex-row @lg:flex-row @xl:flex-row" />
                <view class="@h-sm:flex-row @h-md:flex-row @h-lg:flex-row @h-xl:flex-row" />
            </view>
        </view>
    };
}
