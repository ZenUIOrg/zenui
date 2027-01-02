//! `Toggle` 交互工作台：Default/Outline 变体 × Sm/Default/Lg 尺寸、光学图标留白与软禁用态。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle,
    Toggle, ToggleSize, ToggleVariant,
};

/// `zenui::shadcn::Toggle` 交互工作台页面。
#[component]
pub fn TogglePage() -> MountResult<MountPlan> {
    let bold = signal(true);
    let italic = signal(false);
    let bookmark = signal(false);
    let summary = memo(move || {
        format!(
            "Bold:{} · Italic:{} · Bookmark:{}",
            if bold.get() { "on" } else { "off" },
            if italic.get() { "on" } else { "off" },
            if bookmark.get() { "on" } else { "off" },
        )
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Toggles"</CardTitle>
                    <CardDescription>
                        "Native <button type=\"button\"> toggles with aria-pressed, optical icon padding, and UIA TogglePattern."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{summary}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-row flex-wrap items-center gap-3">
                    <Toggle
                        aria:label="Toggle bold"
                        pressed={bold}
                        on_pressed_change={move |next: bool, _| bold.set(next)}
                    >
                        <icon glyph={zenui::icons::BOLD} />
                    </Toggle>
                    <Toggle
                        aria:label="Toggle italic"
                        variant={ToggleVariant::Outline}
                        pressed={italic}
                        on_pressed_change={move |next: bool, _| italic.set(next)}
                    >
                        <icon glyph={zenui::icons::ITALIC} />
                    </Toggle>
                    <Toggle
                        aria:label="Toggle bookmark"
                        variant={ToggleVariant::Outline}
                        pressed={bookmark}
                        on_pressed_change={move |next: bool, _| bookmark.set(next)}
                    >
                        <icon glyph={zenui::icons::STAR} data:icon="inline-start" />
                        <text>"Star"</text>
                    </Toggle>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Size & Disabled Matrix"</CardTitle>
                    <CardDescription>"Sm (28px), Default (32px), Lg (36px), hard-disabled, and focusable-when-disabled."</CardDescription>
                </CardHeader>
                <CardContent class="flex flex-row flex-wrap items-center gap-3">
                    <Toggle aria:label="Small toggle" variant={ToggleVariant::Outline} size={ToggleSize::Sm} pressed={true}>
                        "Small"
                    </Toggle>
                    <Toggle aria:label="Default toggle" variant={ToggleVariant::Outline} size={ToggleSize::Default} pressed={true}>
                        "Default"
                    </Toggle>
                    <Toggle aria:label="Large toggle" variant={ToggleVariant::Outline} size={ToggleSize::Lg} pressed={true}>
                        "Large"
                    </Toggle>
                    <Toggle aria:label="Disabled toggle" variant={ToggleVariant::Outline} disabled={true}>
                        "Disabled"
                    </Toggle>
                    <Toggle
                        aria:label="Soft disabled toggle"
                        variant={ToggleVariant::Outline}
                        disabled={true}
                        focusable_when_disabled={true}
                    >
                        "Focusable Disabled"
                    </Toggle>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
