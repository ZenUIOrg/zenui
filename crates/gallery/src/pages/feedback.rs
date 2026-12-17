//! 反馈页面：实时区域、警报、toast 队列、进度、测量、循环动画与空状态。

use zenui::prelude::*;
use zenui::ui::{
    Alert, AlertOptions, AlertVariant, Avatar, AvatarOptions, Badge, BadgeContent, BadgeOptions,
    Kbd, KbdKeys, Meter, MeterOptions, Progress, ProgressOptions, ProgressValue, Separator,
    SeparatorOptions, SeparatorOrientation, Skeleton, SkeletonOptions, SkeletonShape, Spinner,
    SpinnerOptions, ToastHost, ToastOptions, ToastPlacement, ToastQueue, ToastRequest,
    ToastVariant, VisuallyHidden,
};

/// 状态、警报、toast、进度、测量、循环动画与空状态。
#[component]
pub(crate) fn FeedbackPage() -> MountResult<MountPlan> {
    let queue = ToastQueue::new(ToastOptions::new(2, ToastPlacement::BottomRight))?;
    let saved_queue = queue.clone();
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Feedback"</text>
            <text class="text-sm text-muted">
                "Live regions, banners, queued toasts, progress, meters and looping indicators share the same tokens; reduced motion samples the static frame."
            </text>
            <view role="status" label="Saved status" class="flex flex-row gap-2 items-center p-3 bg-control rounded-md">
                <icon name="check" class="w-4 h-4" />
                <text class="text-sm">"All changes saved."</text>
            </view>
            <view role="alert" label="Sync failed" class="flex flex-row gap-2 items-center p-3 bg-danger text-inverse rounded-md">
                <icon name="x" class="w-4 h-4" />
                <text class="text-sm">"Sync failed. The local copy is unchanged."</text>
            </view>
            <view class="flex flex-col gap-2">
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
            <view class="flex flex-col gap-2">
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
            <view class="flex flex-row gap-3 items-center">
                <text class="text-xs text-muted">"Keys"</text>
                <Kbd keys="Ctrl+Shift+P" />
                <Kbd keys={KbdKeys::keys(["Alt", "Enter"])} />
                <VisuallyHidden text="Keyboard shortcuts are displayed as keycaps." />
            </view>
            <view class="flex flex-row gap-4 items-center">
                <button
                    class="bg-control rounded-md px-3 py-1"
                    label="Show toast"
                    on:click={move || {
                        let _ = saved_queue.push(
                            ToastRequest::new("Draft saved")
                                .description("Stored locally")
                                .variant(ToastVariant::Success),
                        );
                        let _ = saved_queue.push(
                            ToastRequest::new("Upload failed")
                                .description("Retry from the queue")
                                .variant(ToastVariant::Danger),
                        );
                    }}
                >"Show toast"</button>
                <text class="text-xs text-muted">"ToastHost renders the fixed lanes and live regions."</text>
                <ToastHost controller={queue} />
            </view>
            <view class="flex flex-col gap-1">
                <view class="flex flex-row justify-between items-center">
                    <text class="text-sm font-medium">"Upload progress"</text>
                    <text class="text-xs text-muted">"60%"</text>
                </view>
                <Progress
                    label="Upload progress"
                    value={60.0}
                    options={ProgressOptions::default().show_value(true)}
                />
                <Progress
                    label="Waiting for server"
                    value={ProgressValue::indeterminate()}
                    options={ProgressOptions::default()}
                />
            </view>
            <Separator options={SeparatorOptions::default()} />
            <view class="flex flex-row gap-4 items-center" style:height={once(px(48.0))}>
                <view class="flex flex-row gap-2 items-center">
                    <Spinner label="Loading workspace" options={SpinnerOptions::default()} />
                    <text class="text-sm">"Loading workspace"</text>
                </view>
                <Separator options={SeparatorOptions::default().orientation(SeparatorOrientation::Vertical)} />
                <view class="flex flex-row gap-2 items-center">
                    <Badge content="New" options={BadgeOptions::default()} />
                    <Badge
                        content={BadgeContent::count(7)}
                        options={BadgeOptions::default().max(5).label("7 unread")}
                    />
                    <Badge
                        content={BadgeContent::dot()}
                        options={BadgeOptions::default().label("Live status")}
                    />
                </view>
            </view>
            <view class="flex flex-row gap-4 items-center">
                <Avatar name="Ada Lovelace" options={AvatarOptions::default()} />
                <Avatar
                    name="Grace Hopper"
                    options={AvatarOptions::default().image("checker")}
                />
                <Avatar name="Team" options={AvatarOptions::default().fallback_icon("eye")} />
                <view class="flex flex-col gap-2 flex-1">
                    <Skeleton options={SkeletonOptions::default()} />
                    <Skeleton
                        options={SkeletonOptions::default()
                            .shape(SkeletonShape::Rectangle)
                            .width(Length::percent(60.0))
                            .height(px(12.0))}
                    />
                    <view class="flex flex-row gap-2 items-center">
                        <Skeleton
                            options={SkeletonOptions::default()
                                .shape(SkeletonShape::Circle)
                                .static_placeholder()}
                        />
                        <text class="text-xs text-muted">"Static circular placeholder"</text>
                    </view>
                </view>
            </view>
            <view class="flex flex-col items-center justify-between gap-2 p-6 bg-surface border rounded-md">
                <icon name="search" class="w-6 h-6 text-muted" />
                <text class="text-sm font-medium">"No results"</text>
                <text class="text-xs text-muted">"Try a different query; this empty state is static."</text>
            </view>
        </view>
    }
}
