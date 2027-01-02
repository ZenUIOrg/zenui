//! `Alert` 交互工作台：Default / Destructive 变体、图标双列网格、AlertAction 与实时区域预览。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, Badge, BadgeVariant, Button,
    ButtonSize, ButtonVariant, Card, CardAction, CardContent, CardDescription, CardHeader,
    CardTitle,
};

/// `zenui::shadcn::Alert` 交互工作台页面。
#[component]
pub fn AlertPage() -> MountResult<MountPlan> {
    let destructive = signal(false);
    let with_icon = signal(true);
    let with_action = signal(true);
    let retries = signal(0u32);

    let retry_badge = memo(move || format!("Action clicks: {}", retries.get()));

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Alert Playground"</CardTitle>
                    <CardDescription>
                        "Toggle Default vs Destructive, leading icon 2-column auto-grid, and trailing AlertAction."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{retry_badge}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Toggle destructive alert"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={destructive}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || destructive.set(!destructive.get())}
                        >
                            "Destructive"
                        </Button>
                        <Button
                            aria:label="Toggle alert icon"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={with_icon}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || with_icon.set(!with_icon.get())}
                        >
                            "Leading Icon"
                        </Button>
                        <Button
                            aria:label="Toggle alert action"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={with_action}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || with_action.set(!with_action.get())}
                        >
                            "AlertAction"
                        </Button>
                    </view>

                    <Show
                        when={destructive}
                        fallback={move || view! {
                            <LiveAlertSample
                                variant={AlertVariant::Default}
                                with_icon={with_icon}
                                with_action={with_action}
                                retries={retries}
                            />
                        }}
                    >
                        <LiveAlertSample
                            variant={AlertVariant::Destructive}
                            with_icon={with_icon}
                            with_action={with_action}
                            retries={retries}
                        />
                    </Show>
                </CardContent>
            </Card>

            <view class="flex flex-col gap-4 bg-transparent">
                <Alert variant={AlertVariant::Default}>
                    <icon glyph={zenui::icons::CIRCLE_CHECK} />
                    <AlertTitle>"Deployment complete"</AlertTitle>
                    <AlertDescription>
                        "Your DX12 DComp pipeline passed all verification gates."
                    </AlertDescription>
                </Alert>

                <Alert variant={AlertVariant::Destructive}>
                    <icon glyph={zenui::icons::CIRCLE_ALERT} />
                    <AlertTitle>"Payment failed"</AlertTitle>
                    <AlertDescription>
                        <text>"Your card was declined by the issuing bank."</text>
                        <text>"Update your billing method or retry in a few minutes."</text>
                    </AlertDescription>
                    <AlertAction>
                        <Button
                            aria:label="Retry alert action"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            on:click={move || retries.set(retries.get() + 1)}
                        >
                            "Retry"
                        </Button>
                    </AlertAction>
                </Alert>

                <Alert variant={AlertVariant::Default}>
                    <AlertTitle>"Plain text alert without icon"</AlertTitle>
                    <AlertDescription>
                        "Falls back cleanly to a single-column grid when no direct icon child is mounted."
                    </AlertDescription>
                </Alert>
            </view>
        </GalleryPageScroll>
    }
}

#[component]
fn LiveAlertSample(
    variant: AlertVariant,
    with_icon: Signal<bool>,
    with_action: Signal<bool>,
    retries: Signal<u32>,
) -> MountResult<MountPlan> {
    let icon_glyph = match variant {
        AlertVariant::Default => zenui::icons::INFO,
        AlertVariant::Destructive => zenui::icons::TRIANGLE_ALERT,
    };
    let title = match variant {
        AlertVariant::Default => "Heads up!",
        AlertVariant::Destructive => "Connection lost",
    };
    let body = match variant {
        AlertVariant::Default => {
            "Alert publishes role=\"alert\" (assertive live region) with nova grid layout."
        }
        AlertVariant::Destructive => {
            "Destructive variant tints title, icon, and description via *:data-[slot=alert-description]:text-destructive/90."
        }
    };
    view! {
        <Alert aria:label="Playground alert" variant={variant}>
            <Show when={with_icon}>
                <icon glyph={icon_glyph} />
            </Show>
            <AlertTitle>{title}</AlertTitle>
            <AlertDescription>{body}</AlertDescription>
            <Show when={with_action}>
                <AlertAction>
                    <Button
                        aria:label="Playground alert action"
                        variant={ButtonVariant::Outline}
                        size={ButtonSize::Xs}
                        on:click={move || retries.set(retries.get() + 1)}
                    >
                        "Undo"
                    </Button>
                </AlertAction>
            </Show>
        </Alert>
    }
}
