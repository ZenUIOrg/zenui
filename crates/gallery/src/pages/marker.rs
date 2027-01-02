//! `Marker` 交互工作台：Default / Separator / Border 变体、`MarkerIcon` 与 `MarkerContent`。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, Marker, MarkerContent, MarkerIcon, MarkerVariant,
};

/// `zenui::shadcn::Marker` 交互工作台页面。
#[component]
pub fn MarkerPage() -> MountResult<MountPlan> {
    let variant = signal(MarkerVariant::Separator);

    let is_default = memo(move || variant.get() == MarkerVariant::Default);
    let is_separator = memo(move || variant.get() == MarkerVariant::Separator);
    let is_border = memo(move || variant.get() == MarkerVariant::Border);
    let badge_text = memo(move || format!("variant={}", variant.get().as_str()));

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Marker Playground"</CardTitle>
                    <CardDescription>
                        "Switch Default, Separator (::before/::after hairline), and Border (bottom divider) section markers."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{badge_text}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Marker variant default"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_default}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || variant.set(MarkerVariant::Default)}
                        >
                            "Default"
                        </Button>
                        <Button
                            aria:label="Marker variant separator"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_separator}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || variant.set(MarkerVariant::Separator)}
                        >
                            "Separator"
                        </Button>
                        <Button
                            aria:label="Marker variant border"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_border}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || variant.set(MarkerVariant::Border)}
                        >
                            "Border"
                        </Button>
                    </view>

                    <view class="p-6 rounded-lg border border-dashed border-border bg-muted/20">
                        <Show when={is_default}>
                            <Marker aria:label="Playground marker" variant={MarkerVariant::Default}>
                                <MarkerIcon>
                                    <icon glyph={zenui::icons::CLOCK} />
                                </MarkerIcon>
                                <MarkerContent>"Today · 14:30 UTC"</MarkerContent>
                            </Marker>
                        </Show>
                        <Show when={is_separator}>
                            <Marker aria:label="Playground marker" variant={MarkerVariant::Separator}>
                                <MarkerContent>"Or continue with"</MarkerContent>
                            </Marker>
                        </Show>
                        <Show when={is_border}>
                            <Marker aria:label="Playground marker" variant={MarkerVariant::Border}>
                                <MarkerIcon>
                                    <icon glyph={zenui::icons::INFO} />
                                </MarkerIcon>
                                <MarkerContent>"Release Notes & Changelog"</MarkerContent>
                            </Marker>
                        </Show>
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader>
                    <CardTitle>"All Marker Variants"</CardTitle>
                </CardHeader>
                <CardContent class="flex flex-col gap-5">
                    <Marker variant={MarkerVariant::Default}>
                        <MarkerIcon><icon glyph={zenui::icons::STAR} /></MarkerIcon>
                        <MarkerContent>"Default inline section caption"</MarkerContent>
                    </Marker>
                    <Marker variant={MarkerVariant::Separator}>
                        <MarkerContent>"Separator centered between ::before and ::after rules"</MarkerContent>
                    </Marker>
                    <Marker variant={MarkerVariant::Border}>
                        <MarkerIcon><icon glyph={zenui::icons::FILE_TEXT} /></MarkerIcon>
                        <MarkerContent class="flex flex-row flex-wrap items-baseline gap-x-1">
                            <text>"Bordered section heading with"</text>
                            <text role="link" tab-index={0} class="cursor-pointer">"linked reference"</text>
                        </MarkerContent>
                    </Marker>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
