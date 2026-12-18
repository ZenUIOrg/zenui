//! 动作页面：组件层的按钮变体、尺寸、图标、切换、链接与表单提交。

use zenui::prelude::*;
use zenui::ui::behavior::kernel::ChangeDetails;
use zenui::ui::{
    Button, ButtonOptions, ButtonSize, ButtonVariant, IconButton, IconButtonOptions, Link,
    LinkOptions, TextField, TextFieldOptions, TextFieldValue, ToggleButton,
};

/// 按钮、图标、切换、链接与提交动作。
#[component]
pub(crate) fn ActionsPage() -> MountResult<MountPlan> {
    let last = signal(String::from("none"));
    let pinned = signal(true);
    let visited = signal(false);
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Actions"</text>
            <text class="text-sm text-muted">
                "Button covers primary, secondary, ghost and destructive variants; sizes, icons, toggles and links share the same pressable behavior."
            </text>
            <view class="flex flex-row flex-wrap gap-3 items-center">
                <Button
                    label="Primary action"
                    on_click={move || last.set(String::from("primary"))}
                    options={ButtonOptions::default()
                        .variant(ButtonVariant::Primary)
                        .access_key('p')}
                />
                <Button
                    label="Secondary action"
                    on_click={move || last.set(String::from("secondary"))}
                    options={ButtonOptions::default()}
                />
                <Button
                    label="Ghost action"
                    on_click={move || last.set(String::from("ghost"))}
                    options={ButtonOptions::default().variant(ButtonVariant::Ghost)}
                />
                <Button
                    label="Danger action"
                    on_click={move || last.set(String::from("danger"))}
                    options={ButtonOptions::default().variant(ButtonVariant::Destructive)}
                />
                <ToggleButton
                    label="Selected action"
                    pressed={pinned}
                    on_change={move |next: bool, _: ChangeDetails| {
                        pinned.set(next);
                        last.set(String::from("selected"));
                    }}
                    options={ButtonOptions::default()}
                />
                <Button
                    label="Disabled action"
                    on_click={|| {}}
                    options={ButtonOptions::default().disabled(true)}
                />
                <Button
                    label="Saving action"
                    on_click={|| {}}
                    options={ButtonOptions::default().loading(true)}
                />
            </view>
            <view class="flex flex-row flex-wrap gap-3 items-center">
                <Button
                    label="Small action"
                    on_click={move || last.set(String::from("small"))}
                    options={ButtonOptions::default().size(ButtonSize::Small)}
                />
                <Button
                    label="Large action"
                    on_click={move || last.set(String::from("large"))}
                    options={ButtonOptions::default().size(ButtonSize::Large)}
                />
                <Button
                    label="Search"
                    on_click={move || last.set(String::from("search"))}
                    options={ButtonOptions::default().icon("search")}
                />
                <IconButton
                    label="Add item"
                    icon="plus"
                    on_click={move || last.set(String::from("add"))}
                    options={IconButtonOptions::default()}
                />
                <IconButton
                    label="Remove item"
                    icon="x"
                    on_click={move || last.set(String::from("remove"))}
                    options={IconButtonOptions::default().variant(ButtonVariant::Destructive)}
                />
                <Link
                    label="Read the docs"
                    on_click={move || {
                        visited.set(true);
                        last.set(String::from("docs"));
                    }}
                    options={LinkOptions::default().visited(visited).access_key('d')}
                />
            </view>
            <form
                class="flex flex-row gap-2 items-center p-3 bg-control rounded-md"
                on:submit={move |_event: &mut SubmitEvent| last.set(String::from("submit"))}
            >
                <TextField
                    label="Command"
                    value={TextFieldValue::Uncontrolled(String::new())}
                    on_input={|_next: String| {}}
                    options={TextFieldOptions::new().placeholder("Type a command")}
                />
                <button
                    type="submit"
                    class="bg-accent text-inverse rounded-md px-3 py-1"
                    label="Run command"
                >"Run"</button>
            </form>
            <text class="text-xs text-muted">{move || format!("Last action: {}", last.get())}</text>
        </view>
    }
}
