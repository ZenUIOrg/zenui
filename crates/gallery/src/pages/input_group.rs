//! `InputGroup` 交互工作台：行首/行尾/顶部/底部附着槽、内嵌按钮、`Kbd`、密码切换与多行工具栏。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, ButtonVariant, Card, CardAction, CardContent, CardDescription, CardHeader,
    CardTitle, InputGroup, InputGroupAddon, InputGroupAddonAlign, InputGroupButton,
    InputGroupButtonSize, InputGroupInput, InputGroupText, InputGroupTextarea, Kbd,
};

/// `zenui::shadcn::InputGroup` 交互工作台页面。
#[component]
pub fn InputGroupPage() -> MountResult<MountPlan> {
    let query = signal(String::new());
    let domain = signal(String::from("zenui"));
    let password = signal(String::from("s3cr3t-pass"));
    let masked = signal(true);
    let prompt = signal(String::from("Summarize the layout audit findings."));
    let sent_count = signal(0u32);

    let search_ref = element_ref();
    let domain_ref = element_ref();
    let summary_badge = memo(move || {
        format!(
            "Search: {} · Sent: {}",
            if query.get().is_empty() {
                String::from("empty")
            } else {
                query.get()
            },
            sent_count.get()
        )
    });
    let prompt_chars = memo(move || format!("{} chars", prompt.get().chars().count()));

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Inline Addons (Icons, Text, Kbd & Buttons)"</CardTitle>
                    <CardDescription>
                        "Single outer border & focus ring driven by :has([data-slot=input-group-control]:focus-visible), with logical LTR/RTL padding."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{summary_badge}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4 max-w-lg">
                    <InputGroup>
                        <InputGroupAddon align={InputGroupAddonAlign::InlineStart} target={search_ref}>
                            <icon glyph={zenui::icons::SEARCH} aria:hidden={true} />
                        </InputGroupAddon>
                        <InputGroupInput
                            ref={search_ref}
                            aria:label="Search components"
                            value={query}
                            placeholder={Read::Static(String::from("Search components..."))}
                            on_value_change={move |next: String, _| query.set(next)}
                        />
                        <InputGroupAddon align={InputGroupAddonAlign::InlineEnd}>
                            <Kbd>"Ctrl+K"</Kbd>
                        </InputGroupAddon>
                    </InputGroup>

                    <InputGroup>
                        <InputGroupAddon align={InputGroupAddonAlign::InlineStart} target={domain_ref}>
                            <InputGroupText>"https://"</InputGroupText>
                        </InputGroupAddon>
                        <InputGroupInput
                            ref={domain_ref}
                            aria:label="Subdomain"
                            value={domain}
                            on_value_change={move |next: String, _| domain.set(next)}
                        />
                        <InputGroupAddon align={InputGroupAddonAlign::InlineEnd}>
                            <InputGroupText>".zenui.dev"</InputGroupText>
                        </InputGroupAddon>
                    </InputGroup>

                    <InputGroup>
                        <InputGroupAddon align={InputGroupAddonAlign::InlineStart}>
                            <icon glyph={zenui::icons::LOCK} aria:hidden={true} />
                        </InputGroupAddon>
                        <InputGroupInput
                            aria:label="Grouped password"
                            value={password}
                            password={masked}
                            on_value_change={move |next: String, _| password.set(next)}
                        />
                        <InputGroupAddon align={InputGroupAddonAlign::InlineEnd}>
                            <InputGroupButton
                                aria:label="Toggle grouped password"
                                size={InputGroupButtonSize::IconXs}
                                on:click={move || masked.set(!masked.get())}
                            >
                                <Show
                                    when={masked}
                                    fallback={move || view! { <icon glyph={zenui::icons::EYE_OFF} /> }}
                                >
                                    <icon glyph={zenui::icons::EYE} />
                                </Show>
                            </InputGroupButton>
                        </InputGroupAddon>
                    </InputGroup>

                    <view class="flex flex-row flex-wrap gap-3 bg-transparent">
                        <view class="flex-1 min-w-44 bg-transparent">
                            <InputGroup>
                                <InputGroupAddon align={InputGroupAddonAlign::InlineStart}>
                                    <icon glyph={zenui::icons::CIRCLE_ALERT} aria:hidden={true} />
                                </InputGroupAddon>
                                <InputGroupInput
                                    aria:label="Invalid grouped input"
                                    value="invalid-token"
                                    invalid={true}
                                />
                            </InputGroup>
                        </view>
                        <view class="flex-1 min-w-44 bg-transparent">
                            <InputGroup>
                                <InputGroupAddon align={InputGroupAddonAlign::InlineStart}>
                                    <InputGroupText>"$"</InputGroupText>
                                </InputGroupAddon>
                                <InputGroupInput
                                    aria:label="Disabled grouped input"
                                    value="0.00"
                                    disabled={true}
                                />
                            </InputGroup>
                        </view>
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Block Addons with Multiline Textarea"</CardTitle>
                    <CardDescription>
                        "BlockStart & BlockEnd addons switch the group to flex-col h-auto for rich prompt composers."
                    </CardDescription>
                </CardHeader>
                <CardContent class="max-w-lg">
                    <InputGroup>
                        <InputGroupAddon align={InputGroupAddonAlign::BlockStart} class="border-b">
                            <icon glyph={zenui::icons::FILE_TEXT} aria:hidden={true} />
                            <InputGroupText>"audit-prompt.md"</InputGroupText>
                        </InputGroupAddon>
                        <InputGroupTextarea
                            aria:label="Prompt composer"
                            value={prompt}
                            rows={3u16}
                            on_value_change={move |next: String, _| prompt.set(next)}
                        />
                        <InputGroupAddon align={InputGroupAddonAlign::BlockEnd} class="border-t justify-between">
                            <InputGroupText>{prompt_chars}</InputGroupText>
                            <InputGroupButton
                                aria:label="Send prompt"
                                variant={ButtonVariant::Default}
                                size={InputGroupButtonSize::Xs}
                                on:click={move || sent_count.set(sent_count.get() + 1)}
                            >
                                <icon glyph={zenui::icons::ARROW_UP} data:icon="inline-start" />
                                <text>"Send"</text>
                            </InputGroupButton>
                        </InputGroupAddon>
                    </InputGroup>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
