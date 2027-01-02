//! `Empty` 交互工作台：`EmptyMediaVariant`（Default / Icon）、边框切换与操作区布局。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, Empty, EmptyContent, EmptyDescription, EmptyHeader,
    EmptyMedia, EmptyMediaVariant, EmptyTitle,
};

/// `zenui::shadcn::Empty` 交互工作台页面。
#[component]
pub fn EmptyPage() -> MountResult<MountPlan> {
    let media_variant = signal(EmptyMediaVariant::Icon);
    let bordered = signal(true);
    let created = signal(0u32);

    let is_icon = memo(move || media_variant.get() == EmptyMediaVariant::Icon);
    let is_default = memo(move || media_variant.get() == EmptyMediaVariant::Default);
    let container_class = memo(move || {
        if bordered.get() {
            SheetRef::new(recipe!("border border-dashed"))
        } else {
            SheetRef::EMPTY
        }
    });
    let telemetry = memo(move || {
        format!(
            "media={} · created={}",
            media_variant.get().as_str(),
            created.get()
        )
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Empty State Playground"</CardTitle>
                    <CardDescription>
                        "Toggle EmptyMediaVariant (Icon vs Default) and border utility to verify centered spacing and CTA layout."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{telemetry}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Empty media icon"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_icon}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || media_variant.set(EmptyMediaVariant::Icon)}
                        >
                            "Media: Icon"
                        </Button>
                        <Button
                            aria:label="Empty media default"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_default}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || media_variant.set(EmptyMediaVariant::Default)}
                        >
                            "Media: Default"
                        </Button>
                        <Button
                            aria:label="Toggle empty border"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={bordered}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || bordered.set(!bordered.get())}
                        >
                            "Dashed Border"
                        </Button>
                    </view>

                    <Empty aria:label="Playground empty" class={container_class}>
                        <EmptyHeader>
                            <Show when={is_icon}>
                                <EmptyMedia aria:label="Playground empty media" variant={EmptyMediaVariant::Icon}>
                                    <icon glyph={zenui::icons::FOLDER} />
                                </EmptyMedia>
                            </Show>
                            <Show when={is_default}>
                                <EmptyMedia aria:label="Playground empty media" variant={EmptyMediaVariant::Default}>
                                    <icon glyph={zenui::icons::CLOUD_UPLOAD} class="size-10 text-muted-foreground" />
                                </EmptyMedia>
                            </Show>
                            <EmptyTitle>"No Projects Yet"</EmptyTitle>
                            <EmptyDescription>
                                "You haven't created any workspace projects yet. Create one to start shipping."
                            </EmptyDescription>
                        </EmptyHeader>
                        <EmptyContent>
                            <view class="flex flex-row items-center gap-2 bg-transparent">
                                <Button
                                    aria:label="Create project action"
                                    on:click={move || created.set(created.get() + 1)}
                                >
                                    <icon glyph={zenui::icons::PLUS} data:icon="inline-start" />
                                    "Create Project"
                                </Button>
                                <Button variant={ButtonVariant::Outline}>"Import Project"</Button>
                            </view>
                            <text role="link" tab-index={0} class="cursor-pointer text-xs text-muted-foreground hover:text-primary underline underline-offset-4">
                                "Learn More"
                            </text>
                        </EmptyContent>
                    </Empty>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
