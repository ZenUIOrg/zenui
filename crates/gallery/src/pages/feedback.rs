//! 反馈页面：状态区、警报、toast、进度、测量与空状态。

use zenui::prelude::*;
use zenui::ui::{
    Alert, AlertOptions, AlertVariant, Kbd, KbdKeys, Meter, MeterOptions, VisuallyHidden,
};

/// 状态、警报、toast 视觉、进度、测量与空状态。
#[component]
pub(crate) fn FeedbackPage() -> MountResult<MountPlan> {
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Feedback"</text>
            <text class="text-sm text-muted">
                "Live regions, banners, toast visuals, progress, meters and empty states share the same tokens."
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
                <text class="text-xs text-muted">"Alerts"</text>
                <Alert
                    title="Information"
                    description="The workspace syncs automatically."
                    options={AlertOptions::new().variant(AlertVariant::Info)}
                />
                <Alert
                    title="Saved"
                    description="All changes are on disk."
                    options={AlertOptions::new().variant(AlertVariant::Success).icon("check")}
                />
                <Alert
                    title="Warning"
                    description="This action cannot be undone."
                    options={AlertOptions::new()
                        .variant(AlertVariant::Warning)
                        .on_dismiss(|| {})}
                />
                <Alert
                    title="Upload failed"
                    description="Check the connection and retry."
                    options={AlertOptions::new().variant(AlertVariant::Error).icon("x")}
                />
            </view>
            <view class="flex-col gap-2">
                <text class="text-xs text-muted">"Meters"</text>
                <Meter
                    label="Disk usage"
                    value={72.0}
                    options={MeterOptions::new().show_value(true)}
                />
                <Meter
                    label="Response time"
                    value={82.0}
                    options={MeterOptions::new()
                        .thresholds(30.0, 70.0, 50.0)
                        .show_value(true)}
                />
            </view>
            <view class="flex-row gap-3 items-center">
                <text class="text-xs text-muted">"Keys"</text>
                <Kbd keys="Ctrl+Shift+P" />
                <Kbd keys={KbdKeys::keys(["Alt", "Enter"])} />
                <VisuallyHidden text="Keyboard shortcuts are displayed as keycaps." />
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
