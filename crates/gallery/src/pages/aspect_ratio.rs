//! `AspectRatio` 交互工作台：实时切换 `16/9`、`4/3`、`1/1`、`21/9` 宽高比并对比静态网格。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    AspectRatio, Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction,
    CardContent, CardDescription, CardHeader, CardTitle,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RatioPreset {
    Wide16x9,
    Classic4x3,
    Square1x1,
    Ultra21x9,
}

impl RatioPreset {
    const fn label(self) -> &'static str {
        match self {
            Self::Wide16x9 => "16 / 9",
            Self::Classic4x3 => "4 / 3",
            Self::Square1x1 => "1 / 1",
            Self::Ultra21x9 => "21 / 9",
        }
    }
}

/// `zenui::shadcn::AspectRatio` 交互工作台页面。
#[component]
pub fn AspectRatioPage() -> MountResult<MountPlan> {
    let preset = signal(RatioPreset::Wide16x9);
    let is_16_9 = memo(move || preset.get() == RatioPreset::Wide16x9);
    let is_4_3 = memo(move || preset.get() == RatioPreset::Classic4x3);
    let is_1_1 = memo(move || preset.get() == RatioPreset::Square1x1);
    let is_21_9 = memo(move || preset.get() == RatioPreset::Ultra21x9);
    let badge_text = memo(move || format!("--ratio: {}", preset.get().label()));

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive AspectRatio Playground"</CardTitle>
                    <CardDescription>
                        "Switch presets to observe CSS custom property --ratio driving aspect-(--ratio) geometry."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{badge_text}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Aspect ratio 16:9"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_16_9}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || preset.set(RatioPreset::Wide16x9)}
                        >
                            "16 / 9"
                        </Button>
                        <Button
                            aria:label="Aspect ratio 4:3"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_4_3}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || preset.set(RatioPreset::Classic4x3)}
                        >
                            "4 / 3"
                        </Button>
                        <Button
                            aria:label="Aspect ratio 1:1"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_1_1}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || preset.set(RatioPreset::Square1x1)}
                        >
                            "1 / 1"
                        </Button>
                        <Button
                            aria:label="Aspect ratio 21:9"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_21_9}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || preset.set(RatioPreset::Ultra21x9)}
                        >
                            "21 / 9"
                        </Button>
                    </view>

                    <view class="p-6 rounded-lg border border-dashed border-border bg-muted/20 flex items-center justify-center">
                        <Show when={is_16_9}>
                            <AspectRatio
                                aria:label="Playground aspect ratio"
                                ratio={16.0 / 9.0}
                                class="w-[360px] max-w-full rounded-lg overflow-hidden border border-border bg-muted"
                            >
                                <image name="gallery-banner" class="size-full object-cover rounded-[calc(var(--radius-lg)-1px)]" />
                            </AspectRatio>
                        </Show>
                        <Show when={is_4_3}>
                            <AspectRatio
                                aria:label="Playground aspect ratio"
                                ratio={4.0 / 3.0}
                                class="w-[360px] max-w-full rounded-lg overflow-hidden border border-border bg-muted"
                            >
                                <image name="gallery-banner" class="size-full object-cover rounded-[calc(var(--radius-lg)-1px)]" />
                            </AspectRatio>
                        </Show>
                        <Show when={is_1_1}>
                            <AspectRatio
                                aria:label="Playground aspect ratio"
                                ratio={1.0}
                                class="w-[240px] max-w-full rounded-lg overflow-hidden border border-border bg-muted"
                            >
                                <image name="gallery-banner" class="size-full object-cover rounded-[calc(var(--radius-lg)-1px)]" />
                            </AspectRatio>
                        </Show>
                        <Show when={is_21_9}>
                            <AspectRatio
                                aria:label="Playground aspect ratio"
                                ratio={21.0 / 9.0}
                                class="w-[420px] max-w-full rounded-lg overflow-hidden border border-border bg-muted"
                            >
                                <image name="gallery-banner" class="size-full object-cover rounded-[calc(var(--radius-lg)-1px)]" />
                            </AspectRatio>
                        </Show>
                    </view>
                </CardContent>
            </Card>

            <view class="grid grid-cols-3 gap-4 bg-transparent">
                <Card size={zenui::shadcn::CardSize::Sm}>
                    <CardHeader>
                        <CardTitle>"16 / 9 Widescreen"</CardTitle>
                    </CardHeader>
                    <CardContent>
                        <AspectRatio ratio={16.0 / 9.0} class="w-full rounded-md overflow-hidden bg-muted">
                            <image name="gallery-banner" class="size-full object-cover rounded-md" />
                        </AspectRatio>
                    </CardContent>
                </Card>

                <Card size={zenui::shadcn::CardSize::Sm}>
                    <CardHeader>
                        <CardTitle>"4 / 3 Classic"</CardTitle>
                    </CardHeader>
                    <CardContent>
                        <AspectRatio ratio={4.0 / 3.0} class="w-full rounded-md overflow-hidden bg-muted">
                            <image name="gallery-banner" class="size-full object-cover rounded-md" />
                        </AspectRatio>
                    </CardContent>
                </Card>

                <Card size={zenui::shadcn::CardSize::Sm}>
                    <CardHeader>
                        <CardTitle>"1 / 1 Default Square"</CardTitle>
                    </CardHeader>
                    <CardContent>
                        <AspectRatio class="w-full rounded-md overflow-hidden bg-muted">
                            <image name="avatar-ada" class="size-full object-cover rounded-md" />
                        </AspectRatio>
                    </CardContent>
                </Card>
            </view>
        </GalleryPageScroll>
    }
}
