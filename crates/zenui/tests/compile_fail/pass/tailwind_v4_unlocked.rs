//! Tailwind 4.3.5 在 S01 解锁的开放工具类、任意值与多层变体组合。

use zenui::prelude::*;

fn main() {
    let _: MountResult<MountPlan> = view! {
        <view class="bg-[#ff0000] p-[7px] hover:overflow-hidden hover:md:flex-row @sm:container">
            <button class="disabled:w-full dark:hover:focus:active:disabled:bg-accent">"Add"</button>
            <text class="disabled:text-sm">"Label"</text>
        </view>
    };
}
