//! `Card` 交互工作台：尺寸切换（Default / Sm）、页眉动作区、页脚与分割线实时预览。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardFooter, CardHeader, CardSize, CardTitle, Separator,
};

/// `zenui::shadcn::Card` 交互工作台页面。
#[component]
pub fn CardPage() -> MountResult<MountPlan> {
    let size = signal(CardSize::Default);
    let show_action = signal(true);
    let show_footer = signal(true);
    let header_border = signal(false);
    let action_clicks = signal(0u32);

    let is_sm = memo(move || size.get() == CardSize::Sm);
    let is_default = memo(move || size.get() == CardSize::Default);
    let telemetry = memo(move || {
        format!(
            "Size: {} · Action clicks: {}",
            size.get().as_str(),
            action_clicks.get()
        )
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Card Playground"</CardTitle>
                    <CardDescription>
                        "Switch between Default (16px) and Sm (12px) --card-spacing, header border, action slot, and footer."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{telemetry}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Card size default"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_default}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || size.set(CardSize::Default)}
                        >
                            "Size: Default"
                        </Button>
                        <Button
                            aria:label="Card size sm"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_sm}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || size.set(CardSize::Sm)}
                        >
                            "Size: Sm"
                        </Button>
                        <Button
                            aria:label="Toggle CardAction"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={show_action}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || show_action.set(!show_action.get())}
                        >
                            "CardAction"
                        </Button>
                        <Button
                            aria:label="Toggle CardFooter"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={show_footer}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || show_footer.set(!show_footer.get())}
                        >
                            "CardFooter"
                        </Button>
                        <Button
                            aria:label="Toggle header border"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={header_border}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || header_border.set(!header_border.get())}
                        >
                            "Header Border"
                        </Button>
                    </view>

                    <view class="p-6 rounded-lg border border-dashed border-border bg-muted/20 flex items-center justify-center">
                        <Show
                            when={is_sm}
                            fallback={move || view! {
                                <LiveCardSample
                                    size={CardSize::Default}
                                    show_action={show_action}
                                    show_footer={show_footer}
                                    header_border={header_border}
                                    action_clicks={action_clicks}
                                />
                            }}
                        >
                            <LiveCardSample
                                size={CardSize::Sm}
                                show_action={show_action}
                                show_footer={show_footer}
                                header_border={header_border}
                                action_clicks={action_clicks}
                            />
                        </Show>
                    </view>
                </CardContent>
            </Card>

            <view class="grid grid-cols-2 gap-4 bg-transparent">
                <Card size={CardSize::Default}>
                    <CardHeader>
                        <CardTitle>"Default Spacing"</CardTitle>
                        <CardDescription>"Uses --card-spacing: 1rem (16px) with text-base heading."</CardDescription>
                        <CardAction>
                            <Badge variant={BadgeVariant::Outline}>"default"</Badge>
                        </CardAction>
                    </CardHeader>
                    <CardContent>
                        <text class="text-sm text-foreground">
                            "Header automatically switches to a 2-column grid when CardAction is present."
                        </text>
                    </CardContent>
                    <CardFooter class="justify-between">
                        <text class="text-xs text-muted-foreground">"Updated just now"</text>
                        <Button variant={ButtonVariant::Secondary} size={ButtonSize::Sm}>"Inspect"</Button>
                    </CardFooter>
                </Card>

                <Card size={CardSize::Sm}>
                    <CardHeader class="border-b">
                        <CardTitle>"Compact (Sm) Spacing"</CardTitle>
                        <CardDescription>"Uses --card-spacing: 0.75rem (12px) and group-data-[size=sm]/card:text-sm."</CardDescription>
                    </CardHeader>
                    <CardContent class="flex flex-col gap-2">
                        <text class="text-sm text-foreground">
                            "Bordered header adds bottom spacing via [.border-b]:pb-(--card-spacing)."
                        </text>
                        <Separator />
                        <text class="text-xs text-muted-foreground">
                            "CardFooter zeroes bottom padding on the parent Card automatically."
                        </text>
                    </CardContent>
                    <CardFooter class="justify-end gap-2">
                        <Button variant={ButtonVariant::Ghost} size={ButtonSize::Xs}>"Cancel"</Button>
                        <Button variant={ButtonVariant::Default} size={ButtonSize::Xs}>"Deploy"</Button>
                    </CardFooter>
                </Card>
            </view>
        </GalleryPageScroll>
    }
}

#[component]
fn LiveCardSample(
    size: CardSize,
    show_action: Signal<bool>,
    show_footer: Signal<bool>,
    header_border: Signal<bool>,
    action_clicks: Signal<u32>,
) -> MountResult<MountPlan> {
    let header_class = memo(move || {
        if header_border.get() {
            SheetRef::new(recipe!("border-b"))
        } else {
            SheetRef::EMPTY
        }
    });
    view! {
        <Card aria:label="Playground card" size={size} class="w-[420px] max-w-full">
            <CardHeader class={header_class}>
                <CardTitle>"Team Workspace"</CardTitle>
                <CardDescription>"Manage DX12 render budgets and release channels."</CardDescription>
                <Show when={show_action}>
                    <CardAction>
                        <Button
                            aria:label="Card action trigger"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            on:click={move || action_clicks.set(action_clicks.get() + 1)}
                        >
                            "Edit"
                        </Button>
                    </CardAction>
                </Show>
            </CardHeader>
            <CardContent class="flex flex-col gap-1.5">
                <text class="text-sm text-foreground">"Active channel: Stable (240Hz DComp)"</text>
                <text class="text-xs text-muted-foreground">"All local gates and multi-model reviews passing."</text>
            </CardContent>
            <Show when={show_footer}>
                <CardFooter class="justify-between">
                    <text class="text-xs text-muted-foreground">"2 members online"</text>
                    <Button
                        aria:label="Card footer save"
                        variant={ButtonVariant::Default}
                        size={ButtonSize::Sm}
                        on:click={move || action_clicks.set(action_clicks.get() + 1)}
                    >"Save"</Button>
                </CardFooter>
            </Show>
        </Card>
    }
}
