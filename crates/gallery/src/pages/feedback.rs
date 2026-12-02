//! 反馈页面：状态区、警报、toast、进度与空状态。

use zenui::prelude::*;

/// 状态、警报、toast 视觉、进度与空状态。
#[component]
pub(crate) fn FeedbackPage() -> MountResult<MountPlan> {
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Feedback"</text>
            <text class="text-sm text-muted">
                "Live regions, banners, toast visuals, progress and empty states share the same tokens."
            </text>
            <view role="status" label="Saved status" class="flex-row gap-2 items-center p-3 bg-control rounded-md">
                <icon name="check" class="w-4 h-4" />
                <text class="text-sm">"All changes saved."</text>
            </view>
            <view role="alert" label="Sync failed" class="flex-row gap-2 items-center p-3 bg-danger text-inverse rounded-md">
                <icon name="x" class="w-4 h-4" />
                <text class="text-sm">"Sync failed. The local copy is unchanged."</text>
            </view>
            <view class="flex-col gap-2">
                <text class="text-xs text-muted">"Toast stack"</text>
                <view class="flex-col gap-2" style:width={once(px(420.0))}>
                    <view role="status" label="Toast saved" class="flex-row justify-between items-center p-3 bg-surface border rounded-md shadow-md">
                        <text class="text-sm">"Draft saved"</text>
                        <icon name="x" class="w-4 h-4 text-muted" />
                    </view>
                    <view role="alert" label="Toast error" class="flex-row justify-between items-center p-3 bg-surface border rounded-md shadow-md">
                        <text class="text-sm">"Upload failed"</text>
                        <icon name="x" class="w-4 h-4 text-muted" />
                    </view>
                    <view role="status" label="Toast info" class="flex-row justify-between items-center p-3 bg-accent text-inverse rounded-md shadow-lg">
                        <text class="text-sm">"Three files imported"</text>
                        <icon name="chevron-right" class="w-4 h-4" />
                    </view>
                </view>
            </view>
            <view class="flex-col gap-1">
                <view class="flex-row justify-between items-center">
                    <text class="text-sm font-medium">"Upload progress"</text>
                    <text class="text-xs text-muted">"60%"</text>
                </view>
                <view
                    role="progressbar"
                    label="Upload progress"
                    value="60"
                    value-min="0"
                    value-max="100"
                    class="w-full bg-control rounded-full"
                    style:height={once(px(8.0))}
                >
                    <view class="bg-accent rounded-full" style:width={once(px(540.0))} style:height={once(px(8.0))} />
                </view>
            </view>
            <view class="flex-row gap-3 items-center p-3 bg-control rounded-md" style:height={once(px(120.0))}>
                <icon name="more-horizontal" class="w-6 h-6 text-muted" />
                <view class="flex-col gap-1">
                    <text class="text-sm font-medium">"Loading workspace"</text>
                    <text class="text-xs text-muted">"The same glyph renders at every window scale."</text>
                </view>
            </view>
            <view class="flex-col items-center justify-between gap-2 p-6 bg-surface border rounded-md">
                <icon name="search" class="w-6 h-6 text-muted" />
                <text class="text-sm font-medium">"No results"</text>
                <text class="text-xs text-muted">"Try a different query; this empty state is static."</text>
            </view>
        </view>
    }
}
