//! `Label` 交互工作台：`labelled-by` 无障碍绑定、布尔 `group-data-[disabled]` 与 `peer-disabled` 联动态。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader, CardTitle,
    Label,
};

/// `zenui::shadcn::Label` 交互工作台页面。
#[component]
pub fn LabelPage() -> MountResult<MountPlan> {
    let group_disabled = signal(false);
    let peer_disabled = signal(false);
    let label_ref = element_ref();

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Label States & Accessibility Binding"</CardTitle>
                    <CardDescription>
                        "Demonstrates labelled-by association, group data-disabled opacity-50, and peer-disabled:cursor-not-allowed."
                    </CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-5">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Toggle group disabled"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={group_disabled}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || group_disabled.set(!group_disabled.get())}
                        >
                            "group data-disabled"
                        </Button>
                        <Button
                            aria:label="Toggle peer disabled"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={peer_disabled}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || peer_disabled.set(!peer_disabled.get())}
                        >
                            "peer :disabled"
                        </Button>
                    </view>

                    <view
                        aria:label="Disabled group container"
                        class="group flex flex-col gap-2 p-4 rounded-lg border border-border bg-card"
                        data:disabled={group_disabled}
                    >
                        <Label ref={label_ref} aria:label="Group field label">
                            <icon glyph={zenui::icons::MAIL} class="size-3.5 text-muted-foreground" />
                            "Email address"
                        </Label>
                        <text-input
                            labelled-by={label_ref}
                            disabled={group_disabled}
                            class="h-8 w-80 max-w-full rounded-md border border-input bg-background px-2.5 text-sm text-foreground disabled:opacity-50 disabled:cursor-not-allowed"
                        />
                    </view>

                    <view class="flex flex-row items-center gap-3 p-4 rounded-lg border border-border bg-card">
                        <button
                            type="button"
                            class="peer h-7 px-2.5 rounded-md border border-input bg-background text-xs text-foreground disabled:opacity-50"
                            disabled={peer_disabled}
                        >
                            "Peer Control"
                        </button>
                        <Label aria:label="Peer linked label">
                            "Follows preceding .peer:disabled state"
                        </Label>
                    </view>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
