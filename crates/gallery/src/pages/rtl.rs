//! RTL 页面：逻辑对齐、行序与方向性图标。
//!
//! 页面本身不读取方向；矩阵在 LTR 与 RTL 两种环境下挂载同一棵树。

use zenui::prelude::*;

/// 逻辑对齐、行序与方向性图标。
#[component]
pub(crate) fn RtlPage() -> MountResult<MountPlan> {
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"RTL and logical alignment"</text>
            <text class="text-sm text-muted">
                "The same tree is rendered in LTR and RTL cells; flex order, alignment and directional icons flip."
            </text>
            <view class="flex-row justify-between items-center p-3 bg-control rounded-md">
                <text class="text-sm">"Inline start"</text>
                <text class="text-sm">"Center"</text>
                <text class="text-sm">"Inline end"</text>
            </view>
            <view class="flex-row gap-3 items-center">
                <icon name="chevron-right" class="mirror-rtl w-4 h-4" />
                <text class="text-sm">"mirror-rtl chevron-right"</text>
                <icon name="chevron-left" class="w-4 h-4" />
                <text class="text-sm">"unmirrored chevron-left"</text>
            </view>
            <view class="flex-col gap-1 p-3 bg-surface border rounded-md" style:width={once(px(360.0))}>
                <text class="text-sm text-start">"text-start follows the inline start."</text>
                <text class="text-sm text-center">"text-center stays centered."</text>
                <text class="text-sm text-end">"text-end follows the inline end."</text>
            </view>
            <view class="flex-row gap-2 items-center p-3 bg-control rounded-md">
                <view class="px-3 py-2 bg-surface border rounded-sm" style:width={once(px(120.0))}>
                    <text class="text-sm">"First"</text>
                </view>
                <view class="px-3 py-2 bg-surface border rounded-sm" style:width={once(px(120.0))}>
                    <text class="text-sm">"Second"</text>
                </view>
                <view class="px-3 py-2 bg-surface border rounded-sm" style:width={once(px(120.0))}>
                    <text class="text-sm">"Third"</text>
                </view>
            </view>
            <view class="flex-row gap-2 items-center">
                <text class="text-xs text-muted">"Physical padding stays physical:"</text>
                <view class="pl-4 pr-2 py-1 bg-surface border rounded-sm">
                    <text class="text-sm">"pl-4 pr-2"</text>
                </view>
            </view>
        </view>
    }
}
