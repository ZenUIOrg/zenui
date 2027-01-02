//! `Item` 交互工作台：3 变体 × 3 尺寸矩阵、`ItemMedia`（Default/Icon/Image）、`ItemGroup` 与多态链接项。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, Item, ItemActions, ItemContent, ItemDescription,
    ItemFooter, ItemGroup, ItemHeader, ItemMedia, ItemMediaVariant, ItemSeparator, ItemSize,
    ItemTitle, ItemVariant,
};

/// `zenui::shadcn::Item` 交互工作台页面。
#[component]
pub fn ItemPage() -> MountResult<MountPlan> {
    let variant = signal(ItemVariant::Outline);
    let size = signal(ItemSize::Default);
    let link_clicks = signal(0u32);

    let is_var_default = memo(move || variant.get() == ItemVariant::Default);
    let is_var_outline = memo(move || variant.get() == ItemVariant::Outline);
    let is_var_muted = memo(move || variant.get() == ItemVariant::Muted);

    let is_size_default = memo(move || size.get() == ItemSize::Default);
    let is_size_sm = memo(move || size.get() == ItemSize::Sm);
    let is_size_xs = memo(move || size.get() == ItemSize::Xs);

    let combo = memo(move || (variant.get(), size.get()));
    let telemetry = memo(move || {
        format!(
            "{} / {} · link clicks: {}",
            variant.get().as_str(),
            size.get().as_str(),
            link_clicks.get()
        )
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Item Playground"</CardTitle>
                    <CardDescription>
                        "Test Default / Outline / Muted variants across Default / Sm / Xs sizes with media, description, and actions."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{telemetry}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Item variant default"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_var_default}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || variant.set(ItemVariant::Default)}
                        >
                            "Variant: Default"
                        </Button>
                        <Button
                            aria:label="Item variant outline"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_var_outline}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || variant.set(ItemVariant::Outline)}
                        >
                            "Variant: Outline"
                        </Button>
                        <Button
                            aria:label="Item variant muted"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_var_muted}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || variant.set(ItemVariant::Muted)}
                        >
                            "Variant: Muted"
                        </Button>
                        <Button
                            aria:label="Item size default"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_size_default}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || size.set(ItemSize::Default)}
                        >
                            "Size: Default"
                        </Button>
                        <Button
                            aria:label="Item size sm"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_size_sm}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || size.set(ItemSize::Sm)}
                        >
                            "Size: Sm"
                        </Button>
                        <Button
                            aria:label="Item size xs"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_size_xs}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || size.set(ItemSize::Xs)}
                        >
                            "Size: Xs"
                        </Button>
                    </view>

                    <view class="p-4 rounded-lg border border-dashed border-border bg-muted/20">
                        <LiveItemCombo combo={combo} />
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader>
                    <CardTitle>"ItemGroup, Media Variants & Polymorphic Link"</CardTitle>
                    <CardDescription>"role=\"list\" ItemGroup with Icon / Image media, Header / Footer, ItemSeparator, and interactive link."</CardDescription>
                </CardHeader>
                <CardContent>
                    <ItemGroup aria:label="Showcase item list">
                        <Item variant={ItemVariant::Outline}>
                            <ItemMedia variant={ItemMediaVariant::Icon}>
                                <icon glyph={zenui::icons::SHIELD} />
                            </ItemMedia>
                            <ItemContent>
                                <ItemTitle>"Security Verification"</ItemTitle>
                                <ItemDescription>"Two-factor authentication is enabled for your workspace."</ItemDescription>
                            </ItemContent>
                            <ItemActions>
                                <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>"Manage"</Button>
                            </ItemActions>
                        </Item>

                        <ItemSeparator />

                        <Item variant={ItemVariant::Muted}>
                            <ItemHeader>
                                <text class="text-xs font-medium text-muted-foreground">"Team Member"</text>
                                <Badge variant={BadgeVariant::Outline}>"Maintainer"</Badge>
                            </ItemHeader>
                            <ItemMedia variant={ItemMediaVariant::Image}>
                                <image name="avatar-ada" />
                            </ItemMedia>
                            <ItemContent>
                                <ItemTitle>"Ada Lovelace"</ItemTitle>
                                <ItemDescription>"Core renderer and DX12 frame pacing lead."</ItemDescription>
                            </ItemContent>
                            <ItemFooter>
                                <text class="text-xs text-muted-foreground">"Last active 2m ago"</text>
                            </ItemFooter>
                        </Item>

                        <ItemSeparator />

                        <Item
                            aria:label="Polymorphic item link"
                            variant={ItemVariant::Outline}
                            size={ItemSize::Sm}
                            class="cursor-pointer"
                            on:click={move || link_clicks.set(link_clicks.get() + 1)}
                            render={|part| view! { <view role="link" tab-index={0} part={part} /> }}
                        >
                            <ItemMedia variant={ItemMediaVariant::Default}>
                                <icon glyph={zenui::icons::CIRCLE_CHECK} class="size-5 text-primary" />
                            </ItemMedia>
                            <ItemContent>
                                <ItemTitle>"Your profile has been verified."</ItemTitle>
                                <ItemDescription>"Click this polymorphic link item to increment the counter."</ItemDescription>
                            </ItemContent>
                            <ItemActions>
                                <icon glyph={zenui::icons::CHEVRON_RIGHT} class="size-4 text-muted-foreground" />
                            </ItemActions>
                        </Item>
                    </ItemGroup>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}

#[component]
fn LiveItemCombo(combo: Memo<(ItemVariant, ItemSize)>) -> MountResult<MountPlan> {
    let is_d_d = memo(move || combo.get() == (ItemVariant::Default, ItemSize::Default));
    let is_d_s = memo(move || combo.get() == (ItemVariant::Default, ItemSize::Sm));
    let is_d_x = memo(move || combo.get() == (ItemVariant::Default, ItemSize::Xs));
    let is_o_d = memo(move || combo.get() == (ItemVariant::Outline, ItemSize::Default));
    let is_o_s = memo(move || combo.get() == (ItemVariant::Outline, ItemSize::Sm));
    let is_o_x = memo(move || combo.get() == (ItemVariant::Outline, ItemSize::Xs));
    let is_m_d = memo(move || combo.get() == (ItemVariant::Muted, ItemSize::Default));
    let is_m_s = memo(move || combo.get() == (ItemVariant::Muted, ItemSize::Sm));
    let is_m_x = memo(move || combo.get() == (ItemVariant::Muted, ItemSize::Xs));

    view! {
        <view class="w-full bg-transparent">
            <Show when={is_d_d}><PlaygroundItemRow variant={ItemVariant::Default} size={ItemSize::Default} /></Show>
            <Show when={is_d_s}><PlaygroundItemRow variant={ItemVariant::Default} size={ItemSize::Sm} /></Show>
            <Show when={is_d_x}><PlaygroundItemRow variant={ItemVariant::Default} size={ItemSize::Xs} /></Show>
            <Show when={is_o_d}><PlaygroundItemRow variant={ItemVariant::Outline} size={ItemSize::Default} /></Show>
            <Show when={is_o_s}><PlaygroundItemRow variant={ItemVariant::Outline} size={ItemSize::Sm} /></Show>
            <Show when={is_o_x}><PlaygroundItemRow variant={ItemVariant::Outline} size={ItemSize::Xs} /></Show>
            <Show when={is_m_d}><PlaygroundItemRow variant={ItemVariant::Muted} size={ItemSize::Default} /></Show>
            <Show when={is_m_s}><PlaygroundItemRow variant={ItemVariant::Muted} size={ItemSize::Sm} /></Show>
            <Show when={is_m_x}><PlaygroundItemRow variant={ItemVariant::Muted} size={ItemSize::Xs} /></Show>
        </view>
    }
}

#[component]
fn PlaygroundItemRow(variant: ItemVariant, size: ItemSize) -> MountResult<MountPlan> {
    view! {
        <Item aria:label="Playground item" variant={variant} size={size}>
            <ItemMedia variant={ItemMediaVariant::Icon}>
                <icon glyph={zenui::icons::BELL} />
            </ItemMedia>
            <ItemContent>
                <ItemTitle>"Release Pipeline Notifications"</ItemTitle>
                <ItemDescription>"Receive alerts when Windows UIA or GPU readback suites complete."</ItemDescription>
            </ItemContent>
            <ItemActions>
                <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>"Configure"</Button>
            </ItemActions>
        </Item>
    }
}
