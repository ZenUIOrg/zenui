//! `Spinner` 交互工作台：默认 `loader-2` 旋转、尺寸/色彩覆写、按钮/徽标内嵌与自定义 `render` 图标。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription,
    CardHeader, CardTitle, Spinner,
};

/// `zenui::shadcn::Spinner` 交互工作台页面。
#[component]
pub fn SpinnerPage() -> MountResult<MountPlan> {
    let busy = signal(true);

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Spinner Sizes & Colors"</CardTitle>
                    <CardDescription>
                        "Uses Lucide loader-2 with role=\"status\" and default aria:label=\"Loading\" (or aria:hidden inside buttons)."
                    </CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-5">
                    <view class="flex flex-row flex-wrap items-center gap-6 p-4 rounded-lg border border-border bg-card">
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <Spinner class="size-3" aria:label="Small spinner" />
                            <text class="text-xs text-muted-foreground">"size-3"</text>
                        </view>
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <Spinner />
                            <text class="text-xs text-muted-foreground">"size-4 (default)"</text>
                        </view>
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <Spinner class="size-6 text-primary" aria:label="Primary spinner" />
                            <text class="text-xs text-muted-foreground">"size-6 primary"</text>
                        </view>
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <Spinner class="size-8 text-destructive" aria:label="Destructive spinner" />
                            <text class="text-xs text-muted-foreground">"size-8 destructive"</text>
                        </view>
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <Spinner
                                aria:label="Custom loader icon"
                                class="size-6 text-muted-foreground"
                                render={|part| view! { <icon glyph={zenui::icons::LOADER} part={part} /> }}
                            />
                            <text class="text-xs text-muted-foreground">"custom render"</text>
                        </view>
                    </view>

                    <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                        <Button
                            aria:label="Toggle busy button"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Sm}
                            on:click={move || busy.set(!busy.get())}
                        >
                            {move || if busy.get() { "Stop Busy".to_owned() } else { "Start Busy".to_owned() }}
                        </Button>

                        <Button variant={ButtonVariant::Default} pending={busy}>
                            <Show when={busy}>
                                <Spinner aria:hidden={true} data:icon="inline-start" />
                            </Show>
                            "Syncing"
                        </Button>

                        <Badge variant={BadgeVariant::Secondary}>
                            <Spinner aria:hidden={true} data:icon="inline-start" />
                            "Updating"
                        </Badge>
                    </view>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
