//! `ToggleGroup` 交互工作台：单选拼接栏（`spacing = 0`）、多选格式栏、垂直排列与 roving 导航。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle,
    ToggleGroup, ToggleGroupItem, ToggleGroupStyle, ToggleSize, ToggleVariant,
};
use zenui::ui::{DirectionProp, ToggleGroupContext, ToggleGroupOrientation};

/// `zenui::shadcn::ToggleGroup` 交互工作台页面。
#[component]
pub fn ToggleGroupPage(#[optional] direction: DirectionProp) -> MountResult<MountPlan> {
    let formatting = signal(vec![String::from("bold")]);
    let alignment = signal(vec![String::from("left")]);
    let badge_text = memo(move || {
        let fmt_str = if formatting.get().is_empty() {
            String::from("none")
        } else {
            formatting.get().join("+")
        };
        let align_str = alignment
            .get()
            .first()
            .cloned()
            .unwrap_or_else(|| String::from("none"));
        format!("Format: {fmt_str} · Align: {align_str}")
    });

    let multi_ctx = ToggleGroupContext::builder(formatting)
        .multiple(true)
        .direction(direction.clone())
        .on_value_change(move |vals: Vec<String>, _| formatting.set(vals))
        .build();
    let multi_style = ToggleGroupStyle::new()
        .variant(ToggleVariant::Outline)
        .spacing(2);

    let single_ctx = ToggleGroupContext::builder(alignment)
        .multiple(false)
        .deselectable(false)
        .direction(direction)
        .on_value_change(move |vals: Vec<String>, _| alignment.set(vals))
        .build();
    let attached_style = ToggleGroupStyle::new()
        .variant(ToggleVariant::Outline)
        .size(ToggleSize::Sm)
        .spacing(0);

    let vertical_ctx = ToggleGroupContext::builder(vec![String::from("list")])
        .orientation(ToggleGroupOrientation::Vertical)
        .build();
    let vertical_style = ToggleGroupStyle::new()
        .variant(ToggleVariant::Outline)
        .spacing(0);

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Multiple & Attached Single ToggleGroups"</CardTitle>
                    <CardDescription>
                        "Roving keyboard navigation, document-order values, and spacing=0 logical seam flattening (LTR/RTL)."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{badge_text}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-5">
                    <view class="flex flex-col gap-2 bg-transparent">
                        <text class="text-xs font-medium text-muted-foreground">"Multiple (spacing = 2)"</text>
                        <ToggleGroup aria:label="Text formatting" context={multi_ctx} style_config={multi_style}>
                            <ToggleGroupItem aria:label="Bold" context={multi_ctx} value="bold" style_config={multi_style}>
                                <icon glyph={zenui::icons::BOLD} />
                            </ToggleGroupItem>
                            <ToggleGroupItem aria:label="Italic" context={multi_ctx} value="italic" style_config={multi_style}>
                                <icon glyph={zenui::icons::ITALIC} />
                            </ToggleGroupItem>
                            <ToggleGroupItem aria:label="Underline" context={multi_ctx} value="underline" style_config={multi_style}>
                                <icon glyph={zenui::icons::UNDERLINE} />
                            </ToggleGroupItem>
                        </ToggleGroup>
                    </view>

                    <view class="flex flex-col gap-2 bg-transparent">
                        <text class="text-xs font-medium text-muted-foreground">"Single, non-deselectable, attached (spacing = 0, sm)"</text>
                        <ToggleGroup aria:label="Text alignment" context={single_ctx} style_config={attached_style}>
                            <ToggleGroupItem aria:label="Align left" context={single_ctx} value="left" style_config={attached_style}>
                                "Left"
                            </ToggleGroupItem>
                            <ToggleGroupItem aria:label="Align center" context={single_ctx} value="center" style_config={attached_style}>
                                "Center"
                            </ToggleGroupItem>
                            <ToggleGroupItem aria:label="Align right" context={single_ctx} value="right" style_config={attached_style}>
                                "Right"
                            </ToggleGroupItem>
                        </ToggleGroup>
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Vertical Attached Group"</CardTitle>
                    <CardDescription>"Vertical orientation uses Up/Down arrows and flattens top/bottom seams."</CardDescription>
                </CardHeader>
                <CardContent>
                    <ToggleGroup aria:label="View mode" context={vertical_ctx} style_config={vertical_style}>
                        <ToggleGroupItem aria:label="List view" context={vertical_ctx} value="list" style_config={vertical_style}>
                            "List"
                        </ToggleGroupItem>
                        <ToggleGroupItem aria:label="Grid view" context={vertical_ctx} value="grid" style_config={vertical_style}>
                            "Grid"
                        </ToggleGroupItem>
                        <ToggleGroupItem aria:label="Board view" context={vertical_ctx} value="board" style_config={vertical_style}>
                            "Board"
                        </ToggleGroupItem>
                    </ToggleGroup>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
