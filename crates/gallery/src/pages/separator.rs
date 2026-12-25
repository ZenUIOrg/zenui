//! `Separator` 交互工作台：水平/垂直方向、装饰模式切换与工具栏内联示例。

use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, Separator,
};
use zenui::ui::SeparatorOrientation;

/// `zenui::shadcn::Separator` 交互工作台页面。
#[component]
pub fn SeparatorPage() -> MountResult<MountPlan> {
    let orientation = signal(SeparatorOrientation::Horizontal);
    let decorative = signal(false);

    let is_horizontal = memo(move || orientation.get() == SeparatorOrientation::Horizontal);
    let is_vertical = memo(move || orientation.get() == SeparatorOrientation::Vertical);
    let telemetry = memo(move || {
        format!(
            "orientation={} · decorative={}",
            orientation.get().as_str(),
            decorative.get()
        )
    });

    view! {
        <view class="w-full h-full overflow-y-auto flex flex-col gap-6 pe-2 bg-transparent">
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Separator Playground"</CardTitle>
                    <CardDescription>
                        "Delegates to unstyled zenui::ui::Separator for WAI-ARIA role/orientation and decorative spacer semantics."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{telemetry}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="Separator horizontal"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_horizontal}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || orientation.set(SeparatorOrientation::Horizontal)}
                        >
                            "Horizontal"
                        </Button>
                        <Button
                            aria:label="Separator vertical"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_vertical}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || orientation.set(SeparatorOrientation::Vertical)}
                        >
                            "Vertical"
                        </Button>
                        <Button
                            aria:label="Toggle separator decorative"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={decorative}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || decorative.set(!decorative.get())}
                        >
                            "Decorative (role=spacer)"
                        </Button>
                    </view>

                    <view class="p-6 rounded-lg border border-dashed border-border bg-muted/20">
                        <Show when={is_horizontal}>
                            <view class="flex flex-col gap-3 w-full max-w-md bg-transparent">
                                <text class="text-sm font-medium text-foreground">"ZenUI Design Primitives"</text>
                                <Show
                                    when={decorative}
                                    fallback={move || view! {
                                        <Separator aria:label="Playground separator" orientation={SeparatorOrientation::Horizontal} />
                                    }}
                                >
                                    <Separator aria:label="Playground separator" orientation={SeparatorOrientation::Horizontal} decorative={true} />
                                </Show>
                                <text class="text-xs text-muted-foreground">"An accessible, unstyled-core + nova-skin desktop UI library."</text>
                            </view>
                        </Show>
                        <Show when={is_vertical}>
                            <view class="flex flex-row items-center gap-4 h-6 bg-transparent">
                                <text class="text-sm text-foreground">"Docs"</text>
                                <Show
                                    when={decorative}
                                    fallback={move || view! {
                                        <Separator aria:label="Playground separator" orientation={SeparatorOrientation::Vertical} />
                                    }}
                                >
                                    <Separator aria:label="Playground separator" orientation={SeparatorOrientation::Vertical} decorative={true} />
                                </Show>
                                <text class="text-sm text-foreground">"API"</text>
                                <Separator orientation={SeparatorOrientation::Vertical} decorative={true} />
                                <text class="text-sm text-foreground">"Source"</text>
                            </view>
                        </Show>
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader>
                    <CardTitle>"Caller Utility Override"</CardTitle>
                    <CardDescription>"Caller Origin::Utilities overrides the default bg-border and 1px thickness cleanly."</CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-3">
                    <Separator />
                    <Separator class="bg-primary/40 h-[2px]" />
                </CardContent>
            </Card>
        </view>
    }
}
