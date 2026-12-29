//! `Textarea` 交互工作台：多行受控输入、`rows` 自动撑高、快捷键提交与禁用/只读/错误状态矩阵。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle,
    Label, Textarea,
};
use zenui::ui::TextareaSubmitShortcut;

/// `zenui::shadcn::Textarea` 交互工作台页面。
#[component]
pub fn TextareaPage() -> MountResult<MountPlan> {
    let bio = signal(String::from(
        "Building native Windows UI with Rust, Tailwind 4.3.5 cascade, and Pure Tier-0 SDF.",
    ));
    let draft = signal(String::from("Ship Batch 3B form controls today."));
    let last_sent = signal(String::from("Ctrl/Cmd+Enter to send"));

    let bio_lbl = element_ref();
    let draft_lbl = element_ref();
    let invalid_lbl = element_ref();
    let readonly_lbl = element_ref();
    let disabled_lbl = element_ref();

    let stats_badge = memo(move || {
        let text = bio.get();
        let chars = text.chars().count();
        let lines = text.lines().count().max(1);
        format!("{chars} chars · {lines} lines")
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Multiline Textareas"</CardTitle>
                    <CardDescription>
                        "Uses min-h-16 with rows-driven natural height and internal scrolling, plus Mod+Enter quick submit."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{stats_badge}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-5 max-w-lg">
                    <view class="flex flex-col gap-2 bg-transparent">
                        <Label ref={bio_lbl}>"Profile Bio (rows = 4)"</Label>
                        <Textarea
                            aria:label="Profile Bio"
                            labelled-by={bio_lbl}
                            value={bio}
                            rows={4u16}
                            placeholder={Read::Static(String::from("Tell us about your team..."))}
                            on_value_change={move |next: String, _| bio.set(next)}
                        />
                    </view>

                    <view class="flex flex-col gap-2 bg-transparent">
                        <view class="flex flex-row items-center justify-between gap-2 bg-transparent">
                            <Label ref={draft_lbl}>"Quick Note (Ctrl/Cmd+Enter Submit)"</Label>
                            <Badge variant={BadgeVariant::Outline}>{last_sent}</Badge>
                        </view>
                        <Textarea
                            aria:label="Quick Note"
                            labelled-by={draft_lbl}
                            value={draft}
                            rows={3u16}
                            submit_shortcut={TextareaSubmitShortcut::ModEnter}
                            on_value_change={move |next: String, _| draft.set(next)}
                            on_submit={move |text: String, _| {
                                let preview: String = text.chars().take(28).collect();
                                last_sent.set(format!("Sent: {preview}"));
                            }}
                        />
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"States Matrix (Invalid / Read-Only / Disabled)"</CardTitle>
                    <CardDescription>
                        "Consistent destructive focus ring, non-editable read-only text & dimmed disabled surface."
                    </CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-4 max-w-lg">
                    <view class="flex flex-col gap-1.5 bg-transparent">
                        <Label ref={invalid_lbl}>"Invalid Description"</Label>
                        <Textarea
                            aria:label="Invalid Description"
                            labelled-by={invalid_lbl}
                            value="Too short"
                            rows={2u16}
                            invalid={true}
                        />
                    </view>

                    <view class="flex flex-col gap-1.5 bg-transparent">
                        <Label ref={readonly_lbl}>"Read-Only Release Notes"</Label>
                        <Textarea
                            aria:label="Read-Only Release Notes"
                            labelled-by={readonly_lbl}
                            value="v0.9 — Unstyled Input & NativeSelect primitives\nFull RTL logical padding & High Contrast system colors"
                            rows={3u16}
                            read_only={true}
                        />
                    </view>

                    <view class="flex flex-col gap-1.5 bg-transparent">
                        <Label ref={disabled_lbl}>"Disabled Notes"</Label>
                        <Textarea
                            aria:label="Disabled Notes"
                            labelled-by={disabled_lbl}
                            value="Archiving disabled by workspace policy."
                            rows={2u16}
                            disabled={true}
                        />
                    </view>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
