//! `Skeleton` 交互工作台：脉冲占位、圆形/卡片组合骨架与调用方 `animate-none` 覆写。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader, CardTitle,
    Skeleton,
};

/// `zenui::shadcn::Skeleton` 交互工作台页面。
#[component]
pub fn SkeletonPage() -> MountResult<MountPlan> {
    let animated = signal(true);
    let circle_class = memo(move || {
        if animated.get() {
            SheetRef::new(recipe!("size-12 shrink-0 rounded-full"))
        } else {
            SheetRef::new(recipe!("size-12 shrink-0 rounded-full animate-none"))
        }
    });
    let line_long_class = memo(move || {
        if animated.get() {
            SheetRef::new(recipe!("h-4 w-64 max-w-full"))
        } else {
            SheetRef::new(recipe!("h-4 w-64 max-w-full animate-none"))
        }
    });
    let line_short_class = memo(move || {
        if animated.get() {
            SheetRef::new(recipe!("h-4 w-48 max-w-full"))
        } else {
            SheetRef::new(recipe!("h-4 w-48 max-w-full animate-none"))
        }
    });
    let card_title_class = memo(move || {
        if animated.get() {
            SheetRef::new(recipe!("h-4 w-32"))
        } else {
            SheetRef::new(recipe!("h-4 w-32 animate-none"))
        }
    });
    let card_desc_class = memo(move || {
        if animated.get() {
            SheetRef::new(recipe!("h-3 w-48 max-w-full"))
        } else {
            SheetRef::new(recipe!("h-3 w-48 max-w-full animate-none"))
        }
    });
    let card_media_class = memo(move || {
        if animated.get() {
            SheetRef::new(recipe!("h-24 w-full rounded-lg"))
        } else {
            SheetRef::new(recipe!("h-24 w-full rounded-lg animate-none"))
        }
    });
    let card_foot_class = memo(move || {
        if animated.get() {
            SheetRef::new(recipe!("h-3 w-40"))
        } else {
            SheetRef::new(recipe!("h-3 w-40 animate-none"))
        }
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Skeleton Loading Placeholders"</CardTitle>
                    <CardDescription>
                        "Publishes role=\"spacer\" and aria-hidden=\"true\" so assistive technologies skip placeholders completely."
                    </CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-5">
                    <view class="flex flex-row items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Toggle skeleton pulse"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={animated}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || animated.set(!animated.get())}
                        >
                            {move || if animated.get() { "Pulse: On".to_owned() } else { "Pulse: Off (animate-none)".to_owned() }}
                        </Button>
                    </view>

                    <view class="flex flex-row items-center gap-4 p-4 rounded-lg border border-border bg-card">
                        <Skeleton class={circle_class} />
                        <view class="flex flex-col gap-2 bg-transparent">
                            <Skeleton class={line_long_class} />
                            <Skeleton class={line_short_class} />
                        </view>
                    </view>

                    <view class="grid grid-cols-2 gap-4 bg-transparent">
                        <Card>
                            <CardHeader>
                                <Skeleton class={card_title_class} />
                                <Skeleton class={card_desc_class} />
                            </CardHeader>
                            <CardContent class="flex flex-col gap-2">
                                <Skeleton class={card_media_class} />
                                <Skeleton class={card_foot_class} />
                            </CardContent>
                        </Card>

                        <Card>
                            <CardHeader>
                                <CardTitle>"Static Override"</CardTitle>
                                <CardDescription>"Caller utilities animate-none & rounded-full override recipe cleanly."</CardDescription>
                            </CardHeader>
                            <CardContent class="flex flex-col gap-2.5">
                                <Skeleton class="h-3 w-full animate-none" />
                                <Skeleton class="h-3 w-4/5 animate-none" />
                                <Skeleton class="h-3 w-3/5 rounded-full animate-none" />
                            </CardContent>
                        </Card>
                    </view>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
