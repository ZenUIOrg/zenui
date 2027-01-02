//! `Badge` 交互工作台：6 变体、逻辑光学图标留白、aria-invalid 环与多态 `role="link"` 渲染。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, badge_variants_part,
};

const fn variant_label(variant: BadgeVariant) -> &'static str {
    match variant {
        BadgeVariant::Default => "Default",
        BadgeVariant::Secondary => "Secondary",
        BadgeVariant::Destructive => "Destructive",
        BadgeVariant::Outline => "Outline",
        BadgeVariant::Ghost => "Ghost",
        BadgeVariant::Link => "Link",
    }
}

/// `zenui::shadcn::Badge` 交互工作台页面。
#[component]
pub fn BadgePage() -> MountResult<MountPlan> {
    let selected_variant = signal(BadgeVariant::Default);
    let invalid = signal(false);
    let with_icon = signal(true);
    let link_clicks = signal(0u32);

    let clicks_label = memo(move || format!("Link clicks: {}", link_clicks.get()));

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Badge Variants & States"</CardTitle>
                    <CardDescription>
                        "6 shadcn nova variants with optical inline-start/end icon padding, aria-invalid ring, and polymorphic role=link hover."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Outline}>{clicks_label}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <BadgeVariantPicker selected={selected_variant} />
                        <Button
                            aria:label="Toggle badge icon"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={with_icon}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || with_icon.set(!with_icon.get())}
                        >
                            "Inline Icon"
                        </Button>
                        <Button
                            aria:label="Toggle badge invalid"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={invalid}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || invalid.set(!invalid.get())}
                        >
                            "aria-invalid"
                        </Button>
                    </view>

                    <view class="p-6 rounded-lg border border-dashed border-border bg-muted/20 flex flex-row items-center justify-center gap-4">
                        <LiveBadgeSample
                            selected={selected_variant}
                            invalid={invalid}
                            with_icon={with_icon}
                        />
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader>
                    <CardTitle>"All 6 Variants Matrix"</CardTitle>
                    <CardDescription>"Plain, inline-start icon, inline-end icon, and polymorphic link render."</CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-3">
                    <BadgeMatrixRows link_clicks={link_clicks} />
                </CardContent>
            </Card>

            <Card>
                <CardHeader>
                    <CardTitle>"Direct Part Composition"</CardTitle>
                    <CardDescription>"Applying badge_variants_part directly onto a custom element."</CardDescription>
                </CardHeader>
                <CardContent class="flex flex-row flex-wrap items-center gap-3">
                    <text
                        aria:label="Direct part badge link"
                        role="link"
                        tab-index={0}
                        class="cursor-pointer"
                        part={badge_variants_part(BadgeVariant::Secondary)}
                        on:click={move || link_clicks.set(link_clicks.get() + 1)}
                    >
                        "badge_variants_part link"
                    </text>
                    <Badge variant={BadgeVariant::Outline} class="rounded-md px-3">
                        "Caller Utility Override"
                    </Badge>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}

#[component]
fn BadgeVariantPicker(selected: Signal<BadgeVariant>) -> MountResult<MountPlan> {
    let mut nodes = Vec::with_capacity(BadgeVariant::ALL.len());
    for candidate in BadgeVariant::ALL {
        let active = memo(move || selected.get() == candidate);
        let label = format!("Select badge variant {}", candidate.as_str());
        let text = variant_label(candidate);
        nodes.push(zenui::view::component("BadgeVariantOpt", move || {
            view! {
                <Button
                    aria:label={once(label.clone())}
                    variant={ButtonVariant::Outline}
                    size={ButtonSize::Xs}
                    aria:pressed={active}
                    class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                    on:click={move || selected.set(candidate)}
                >
                    {text}
                </Button>
            }
        }));
    }
    Ok(MountPlan::new(nodes))
}

#[component]
fn LiveBadgeSample(
    selected: Signal<BadgeVariant>,
    invalid: Signal<bool>,
    with_icon: Signal<bool>,
) -> MountResult<MountPlan> {
    let mut nodes = Vec::with_capacity(BadgeVariant::ALL.len());
    for candidate in BadgeVariant::ALL {
        let is_selected = memo(move || selected.get() == candidate);
        let text = variant_label(candidate);
        nodes.push(zenui::view::component("LiveBadgeBranch", move || {
            view! {
                <Show when={is_selected}>
                    <Badge
                        aria:label="Playground badge"
                        variant={candidate}
                        aria:invalid={invalid}
                    >
                        <Show when={with_icon}>
                            <icon glyph={zenui::icons::CHECK} data:icon="inline-start" />
                        </Show>
                        {text}
                    </Badge>
                </Show>
            }
        }));
    }
    Ok(MountPlan::new(nodes))
}

#[component]
fn BadgeMatrixRows(link_clicks: Signal<u32>) -> MountResult<MountPlan> {
    let mut rows = Vec::with_capacity(BadgeVariant::ALL.len());
    for candidate in BadgeVariant::ALL {
        let name = variant_label(candidate);
        let link_aria = format!("Polymorphic {} badge link", candidate.as_str());
        rows.push(zenui::view::component("BadgeMatrixRow", move || {
            view! {
                <view class="flex flex-row flex-wrap items-center gap-3 py-1.5 border-b border-border/60 last:border-b-0 bg-transparent">
                    <text class="w-24 text-xs font-medium text-muted-foreground">{name}</text>
                    <Badge variant={candidate}>{name}</Badge>
                    <Badge variant={candidate}>
                        <icon glyph={zenui::icons::CHECK} data:icon="inline-start" />
                        "Verified"
                    </Badge>
                    <Badge variant={candidate}>
                        "Docs"
                        <icon glyph={zenui::icons::ARROW_UP_RIGHT} data:icon="inline-end" />
                    </Badge>
                    <Badge
                        aria:label={once(link_aria.clone())}
                        variant={candidate}
                        class="cursor-pointer"
                        on:click={move || link_clicks.set(link_clicks.get() + 1)}
                        render={|part| view! { <text role="link" tab-index={0} part={part} /> }}
                    >
                        "As Link"
                    </Badge>
                </view>
            }
        }));
    }
    Ok(MountPlan::new(rows))
}
