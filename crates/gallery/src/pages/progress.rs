//! `Progress` 交互工作台：确定值阶梯（0%/25%/65%/100%）、不确定态切换、`ProgressLabel`/`ProgressValue` 与自定义轨道。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, Progress, ProgressIndicator, ProgressLabel,
    ProgressTrack, ProgressValue,
};

/// `zenui::shadcn::Progress` 交互工作台页面。
#[component]
pub fn ProgressPage() -> MountResult<MountPlan> {
    let reading: Signal<Option<f64>> = signal(Some(65.0));
    let label_ref = element_ref();
    let custom_label_ref = element_ref();

    let is_0 = memo(move || reading.get() == Some(0.0));
    let is_25 = memo(move || reading.get() == Some(25.0));
    let is_65 = memo(move || reading.get() == Some(65.0));
    let is_100 = memo(move || reading.get() == Some(100.0));
    let is_indeterminate = memo(move || reading.get().is_none());
    let badge_text = memo(move || match reading.get() {
        Some(v) if v >= 100.0 => format!("complete ({v:.0}%)"),
        Some(v) => format!("progressing ({v:.0}%)"),
        None => String::from("indeterminate"),
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Progress Playground"</CardTitle>
                    <CardDescription>
                        "Drive a shared ProgressContext across Progress, ProgressLabel, ProgressValue, ProgressTrack, and ProgressIndicator."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{badge_text}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-5">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Progress 0%"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_0}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || reading.set(Some(0.0))}
                        >
                            "0%"
                        </Button>
                        <Button
                            aria:label="Progress 25%"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_25}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || reading.set(Some(25.0))}
                        >
                            "25%"
                        </Button>
                        <Button
                            aria:label="Progress 65%"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_65}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || reading.set(Some(65.0))}
                        >
                            "65%"
                        </Button>
                        <Button
                            aria:label="Progress 100%"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_100}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || reading.set(Some(100.0))}
                        >
                            "100%"
                        </Button>
                        <Button
                            aria:label="Toggle progress indeterminate"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_indeterminate}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || {
                                if reading.get().is_none() {
                                    reading.set(Some(65.0));
                                } else {
                                    reading.set(None);
                                }
                            }}
                        >
                            "Indeterminate"
                        </Button>
                    </view>

                    <view class="p-6 rounded-lg border border-dashed border-border bg-muted/20">
                        <Progress
                            aria:label="Playground progress"
                            labelled-by={label_ref}
                            value={reading}
                            class="max-w-md"
                        >
                            <ProgressLabel ref={label_ref} value={reading}>"Bundle Upload"</ProgressLabel>
                            <ProgressValue value={reading} />
                        </Progress>
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader>
                    <CardTitle>"Custom Track & Indicator Composition"</CardTitle>
                    <CardDescription>"Set custom_track={true} to compose ProgressTrack and ProgressIndicator with utility overrides."</CardDescription>
                </CardHeader>
                <CardContent>
                    <Progress
                        labelled-by={custom_label_ref}
                        value={80.0}
                        custom_track={true}
                        class="max-w-md"
                    >
                        <ProgressLabel ref={custom_label_ref} value={80.0}>"Shader Cache"</ProgressLabel>
                        <ProgressValue value={80.0} />
                        <ProgressTrack value={80.0} class="h-2.5">
                            <ProgressIndicator value={80.0} class="bg-primary/80" />
                        </ProgressTrack>
                    </Progress>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
