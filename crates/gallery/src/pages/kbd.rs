//! `Kbd` 交互工作台：单键、组合键 `KbdGroup`、按钮内嵌快捷键与 Tooltip 浮层反色自适应。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader, CardTitle,
    Kbd, KbdGroup,
};

/// `zenui::shadcn::Kbd` 与 `KbdGroup` 交互工作台页面。
#[component]
pub fn KbdPage() -> MountResult<MountPlan> {
    let tooltip_preview = signal(true);

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Keycaps & Shortcut Groups"</CardTitle>
                    <CardDescription>
                        "Kbd publishes role=\"kbd\" (UIA Text) with pointer-events-none and adapts inside data-slot=\"tooltip-content\"."
                    </CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-5">
                    <view class="flex flex-row flex-wrap items-center gap-4 bg-transparent">
                        <KbdGroup>
                            <Kbd>"Ctrl"</Kbd>
                            <text class="text-xs text-muted-foreground">"+"</text>
                            <Kbd>"K"</Kbd>
                        </KbdGroup>

                        <KbdGroup>
                            <Kbd>"Ctrl"</Kbd>
                            <Kbd>"Shift"</Kbd>
                            <Kbd>"P"</Kbd>
                        </KbdGroup>

                        <KbdGroup>
                            <Kbd aria:label="Arrow Up">
                                <icon glyph={zenui::icons::ARROW_UP} />
                            </Kbd>
                            <Kbd aria:label="Arrow Down">
                                <icon glyph={zenui::icons::ARROW_DOWN} />
                            </Kbd>
                            <Kbd aria:label="Arrow Left">
                                <icon glyph={zenui::icons::ARROW_LEFT} mirror={false} />
                            </Kbd>
                            <Kbd aria:label="Arrow Right">
                                <icon glyph={zenui::icons::ARROW_RIGHT} mirror={false} />
                            </Kbd>
                        </KbdGroup>
                    </view>

                    <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>
                            "Command Palette"
                            <KbdGroup>
                                <Kbd>"Ctrl"</Kbd>
                                <Kbd>"K"</Kbd>
                            </KbdGroup>
                        </Button>

                        <Button
                            aria:label="Toggle tooltip surface preview"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Sm}
                            aria:pressed={tooltip_preview}
                            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                            on:click={move || tooltip_preview.set(!tooltip_preview.get())}
                        >
                            "Tooltip Surface Preview"
                        </Button>
                    </view>

                    <Show when={tooltip_preview}>
                        <view
                            data:slot="tooltip-content"
                            class="w-fit rounded-md bg-foreground text-background px-3 py-1.5 flex flex-row items-center gap-2 text-xs"
                        >
                            <text>"Save document"</text>
                            <KbdGroup>
                                <Kbd aria:label="Tooltip Kbd Ctrl">"Ctrl"</Kbd>
                                <Kbd aria:label="Tooltip Kbd S">"S"</Kbd>
                            </KbdGroup>
                        </view>
                    </Show>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
