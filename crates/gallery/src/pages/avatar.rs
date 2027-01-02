//! `Avatar` 交互工作台：3 档尺寸、4 态图片加载切换、`AvatarBadge` 与 `AvatarGroup`。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Avatar, AvatarBadge, AvatarFallback, AvatarGroup, AvatarGroupCount, AvatarImage, AvatarSize,
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle,
};
use zenui::ui::{AvatarLoadingStatus, avatar_initials};

/// `zenui::shadcn::Avatar` 交互工作台页面。
#[component]
pub fn AvatarPage() -> MountResult<MountPlan> {
    let size = signal(AvatarSize::Default);
    let loading_status = signal(AvatarLoadingStatus::Loaded);

    let is_sm = memo(move || size.get() == AvatarSize::Sm);
    let is_default = memo(move || size.get() == AvatarSize::Default);
    let is_lg = memo(move || size.get() == AvatarSize::Lg);

    let is_idle = memo(move || loading_status.get() == AvatarLoadingStatus::Idle);
    let is_loading = memo(move || loading_status.get() == AvatarLoadingStatus::Loading);
    let is_loaded = memo(move || loading_status.get() == AvatarLoadingStatus::Loaded);
    let is_error = memo(move || loading_status.get() == AvatarLoadingStatus::Error);

    let telemetry = memo(move || {
        format!(
            "size={} · status={}",
            size.get().as_str(),
            loading_status.get().as_str()
        )
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Avatar Playground"</CardTitle>
                    <CardDescription>
                        "Drive shared AvatarLoadingStatus across Avatar, AvatarImage, and AvatarFallback while switching Sm / Default / Lg."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{telemetry}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Avatar size sm"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_sm}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || size.set(AvatarSize::Sm)}
                        >
                            "Size: Sm (24px)"
                        </Button>
                        <Button
                            aria:label="Avatar size default"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_default}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || size.set(AvatarSize::Default)}
                        >
                            "Size: Default (32px)"
                        </Button>
                        <Button
                            aria:label="Avatar size lg"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_lg}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || size.set(AvatarSize::Lg)}
                        >
                            "Size: Lg (40px)"
                        </Button>
                    </view>

                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Avatar status idle"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_idle}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || loading_status.set(AvatarLoadingStatus::Idle)}
                        >
                            "Status: Idle"
                        </Button>
                        <Button
                            aria:label="Avatar status loading"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_loading}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || loading_status.set(AvatarLoadingStatus::Loading)}
                        >
                            "Status: Loading"
                        </Button>
                        <Button
                            aria:label="Avatar status loaded"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_loaded}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || loading_status.set(AvatarLoadingStatus::Loaded)}
                        >
                            "Status: Loaded"
                        </Button>
                        <Button
                            aria:label="Avatar status error"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_error}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || loading_status.set(AvatarLoadingStatus::Error)}
                        >
                            "Status: Error"
                        </Button>
                    </view>

                    <view class="p-6 rounded-lg border border-dashed border-border bg-muted/20 flex items-center justify-center gap-6">
                        <Show when={is_sm}>
                            <LiveAvatarSample size={AvatarSize::Sm} status={loading_status} />
                        </Show>
                        <Show when={is_default}>
                            <LiveAvatarSample size={AvatarSize::Default} status={loading_status} />
                        </Show>
                        <Show when={is_lg}>
                            <LiveAvatarSample size={AvatarSize::Lg} status={loading_status} />
                        </Show>
                    </view>
                </CardContent>
            </Card>

            <view class="grid grid-cols-2 gap-4 bg-transparent">
                <Card>
                    <CardHeader>
                        <CardTitle>"Sizes & AvatarBadge"</CardTitle>
                        <CardDescription>"Badge scales automatically via group-data-[size=*]/avatar and mirrors in RTL."</CardDescription>
                    </CardHeader>
                    <CardContent class="flex flex-row items-center gap-6">
                        <Avatar size={AvatarSize::Sm}>
                            <AvatarImage src="avatar-ada" alt="Ada Lovelace" />
                            <AvatarFallback>{once(avatar_initials("Ada Lovelace"))}</AvatarFallback>
                            <AvatarBadge class="bg-green-600" />
                        </Avatar>
                        <Avatar size={AvatarSize::Default}>
                            <AvatarImage src="avatar-grace" alt="Grace Hopper" />
                            <AvatarFallback>{once(avatar_initials("Grace Hopper"))}</AvatarFallback>
                            <AvatarBadge>
                                <icon glyph={zenui::icons::CHECK} />
                            </AvatarBadge>
                        </Avatar>
                        <Avatar size={AvatarSize::Lg}>
                            <AvatarImage src="avatar-linus" alt="Linus Torvalds" />
                            <AvatarFallback>{once(avatar_initials("Linus Torvalds"))}</AvatarFallback>
                            <AvatarBadge>
                                <icon glyph={zenui::icons::PLUS} />
                            </AvatarBadge>
                        </Avatar>
                    </CardContent>
                </Card>

                <Card>
                    <CardHeader>
                        <CardTitle>"AvatarGroup & AvatarGroupCount"</CardTitle>
                        <CardDescription>"Stacked ring-2 ring-background avatars with automatic Lg count scaling."</CardDescription>
                    </CardHeader>
                    <CardContent class="flex flex-col gap-4">
                        <AvatarGroup>
                            <Avatar>
                                <AvatarImage src="avatar-ada" alt="Ada" />
                                <AvatarFallback>"AL"</AvatarFallback>
                            </Avatar>
                            <Avatar>
                                <AvatarImage src="avatar-grace" alt="Grace" />
                                <AvatarFallback>"GH"</AvatarFallback>
                            </Avatar>
                            <Avatar>
                                <AvatarImage src="avatar-linus" alt="Linus" />
                                <AvatarFallback>"LT"</AvatarFallback>
                            </Avatar>
                            <AvatarGroupCount>"+3"</AvatarGroupCount>
                        </AvatarGroup>

                        <AvatarGroup>
                            <Avatar size={AvatarSize::Lg}>
                                <AvatarImage src="avatar-ada" alt="Ada Lg" />
                                <AvatarFallback>"AL"</AvatarFallback>
                            </Avatar>
                            <Avatar size={AvatarSize::Lg} status={AvatarLoadingStatus::Error}>
                                <AvatarFallback status={AvatarLoadingStatus::Error}>"ZK"</AvatarFallback>
                            </Avatar>
                            <AvatarGroupCount>
                                <icon glyph={zenui::icons::PLUS} />
                            </AvatarGroupCount>
                        </AvatarGroup>
                    </CardContent>
                </Card>
            </view>
        </GalleryPageScroll>
    }
}

#[component]
fn LiveAvatarSample(
    size: AvatarSize,
    status: Signal<AvatarLoadingStatus>,
) -> MountResult<MountPlan> {
    view! {
        <Avatar aria:label="Playground avatar" size={size} status={status}>
            <AvatarImage src="avatar-ada" alt="Ada Lovelace" status={status} />
            <AvatarFallback status={status}>{once(avatar_initials("Ada Lovelace"))}</AvatarFallback>
            <AvatarBadge>
                <icon glyph={zenui::icons::CHECK} />
            </AvatarBadge>
        </Avatar>
    }
}
