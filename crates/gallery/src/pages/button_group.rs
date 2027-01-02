//! `ButtonGroup` 交互工作台：水平/垂直方向切换、逻辑拼缝拉平、嵌套分组、`ButtonGroupText` 与 `ButtonGroupSeparator`。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonGroup, ButtonGroupOrientation, ButtonGroupSeparator,
    ButtonGroupText, ButtonSize, ButtonVariant, Card, CardAction, CardContent, CardDescription,
    CardHeader, CardTitle,
};

/// `zenui::shadcn::ButtonGroup` 交互工作台页面。
#[component]
pub fn ButtonGroupPage() -> MountResult<MountPlan> {
    let orientation = signal(ButtonGroupOrientation::Horizontal);
    let clicks = signal(0u32);

    let is_horizontal = memo(move || orientation.get() == ButtonGroupOrientation::Horizontal);
    let is_vertical = memo(move || orientation.get() == ButtonGroupOrientation::Vertical);
    let telemetry = memo(move || {
        format!(
            "orientation={} · clicks={}",
            orientation.get().as_str(),
            clicks.get()
        )
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive ButtonGroup Playground"</CardTitle>
                    <CardDescription>
                        "Flattens adjacent seams with logical rounded-s/e and border-s-0 while preserving outer corners in LTR and RTL."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{telemetry}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                        <Button
                            aria:label="ButtonGroup horizontal"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_horizontal}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || orientation.set(ButtonGroupOrientation::Horizontal)}
                        >
                            "Horizontal"
                        </Button>
                        <Button
                            aria:label="ButtonGroup vertical"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            aria:pressed={is_vertical}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || orientation.set(ButtonGroupOrientation::Vertical)}
                        >
                            "Vertical"
                        </Button>
                    </view>

                    <view class="p-6 rounded-lg border border-dashed border-border bg-muted/20 flex items-center justify-center">
                        <Show when={is_horizontal}>
                            <ButtonGroup
                                aria:label="Playground button group"
                                orientation={ButtonGroupOrientation::Horizontal}
                            >
                                <Button
                                    variant={ButtonVariant::Outline}
                                    on:click={move || clicks.set(clicks.get() + 1)}
                                >
                                    <icon glyph={zenui::icons::BOLD} data:icon="inline-start" />
                                    "Bold"
                                </Button>
                                <Button
                                    variant={ButtonVariant::Outline}
                                    on:click={move || clicks.set(clicks.get() + 1)}
                                >
                                    <icon glyph={zenui::icons::ITALIC} data:icon="inline-start" />
                                    "Italic"
                                </Button>
                                <Button
                                    variant={ButtonVariant::Outline}
                                    on:click={move || clicks.set(clicks.get() + 1)}
                                >
                                    <icon glyph={zenui::icons::UNDERLINE} data:icon="inline-start" />
                                    "Underline"
                                </Button>
                            </ButtonGroup>
                        </Show>
                        <Show when={is_vertical}>
                            <ButtonGroup
                                aria:label="Playground button group"
                                orientation={ButtonGroupOrientation::Vertical}
                            >
                                <Button
                                    variant={ButtonVariant::Outline}
                                    size={ButtonSize::Icon}
                                    aria:label="Zoom in"
                                    on:click={move || clicks.set(clicks.get() + 1)}
                                >
                                    <icon glyph={zenui::icons::PLUS} />
                                </Button>
                                <Button
                                    variant={ButtonVariant::Outline}
                                    size={ButtonSize::Icon}
                                    aria:label="Zoom out"
                                    on:click={move || clicks.set(clicks.get() + 1)}
                                >
                                    <icon glyph={zenui::icons::MINUS} />
                                </Button>
                            </ButtonGroup>
                        </Show>
                    </view>
                </CardContent>
            </Card>

            <view class="grid grid-cols-2 gap-4 bg-transparent">
                <Card>
                    <CardHeader>
                        <CardTitle>"Nested Groups & Separators"</CardTitle>
                        <CardDescription>"Nested ButtonGroup auto-spaces with gap-2; ButtonGroupSeparator divides split actions."</CardDescription>
                    </CardHeader>
                    <CardContent class="flex flex-col gap-4">
                        <ButtonGroup class="flex-wrap">
                            <ButtonGroup>
                                <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>"Archive"</Button>
                                <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>"Report"</Button>
                            </ButtonGroup>
                            <ButtonGroup>
                                <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>"Snooze"</Button>
                                <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>"Share"</Button>
                            </ButtonGroup>
                        </ButtonGroup>

                        <ButtonGroup>
                            <Button variant={ButtonVariant::Secondary}>"Deploy"</Button>
                            <ButtonGroupSeparator />
                            <Button variant={ButtonVariant::Secondary} size={ButtonSize::Icon} aria:label="More deploy actions">
                                <icon glyph={zenui::icons::CHEVRON_DOWN} />
                            </Button>
                        </ButtonGroup>
                    </CardContent>
                </Card>

                <Card>
                    <CardHeader>
                        <CardTitle>"ButtonGroupText & Size Radius Alignment"</CardTitle>
                        <CardDescription>"Xs / Sm buttons harmonize to rounded-lg via in-data-[slot=button-group]:rounded-lg."</CardDescription>
                    </CardHeader>
                    <CardContent class="flex flex-col gap-4">
                        <ButtonGroup>
                            <ButtonGroupText>
                                <icon glyph={zenui::icons::LINK} />
                                "https://"
                            </ButtonGroupText>
                            <Button variant={ButtonVariant::Outline}>"zenui.dev"</Button>
                            <Button variant={ButtonVariant::Outline} size={ButtonSize::Icon} aria:label="Copy URL">
                                <icon glyph={zenui::icons::COPY} />
                            </Button>
                        </ButtonGroup>

                        <ButtonGroup>
                            <Button variant={ButtonVariant::Outline} size={ButtonSize::Xs}>"XS"</Button>
                            <Button variant={ButtonVariant::Outline} size={ButtonSize::Xs}>"Group"</Button>
                            <Button variant={ButtonVariant::Outline} size={ButtonSize::Xs}>"Radius"</Button>
                        </ButtonGroup>
                    </CardContent>
                </Card>
            </view>
        </GalleryPageScroll>
    }
}
