//! `Button` 交互式工作台页：实时 Playground + Rust 代码检查器、6 变体 × 状态矩阵、
//! 8 尺寸与按钮组圆角、图标光学留白与 RTL 镜像、原生 `<form>` 提交/重置与多态 `render`。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{Button, ButtonSize, ButtonVariant, Separator, button_variants_part};
use zenui::ui::ButtonType;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaygroundIcon {
    None,
    InlineStart,
    InlineEnd,
}

impl PlaygroundIcon {
    const fn label(self) -> &'static str {
        match self {
            Self::None => "No Icon",
            Self::InlineStart => "Inline Start",
            Self::InlineEnd => "Inline End",
        }
    }
}

const fn variant_label(variant: ButtonVariant) -> &'static str {
    match variant {
        ButtonVariant::Default => "Default",
        ButtonVariant::Outline => "Outline",
        ButtonVariant::Secondary => "Secondary",
        ButtonVariant::Ghost => "Ghost",
        ButtonVariant::Destructive => "Destructive",
        ButtonVariant::Link => "Link",
    }
}

const fn variant_rust(variant: ButtonVariant) -> &'static str {
    match variant {
        ButtonVariant::Default => "ButtonVariant::Default",
        ButtonVariant::Outline => "ButtonVariant::Outline",
        ButtonVariant::Secondary => "ButtonVariant::Secondary",
        ButtonVariant::Ghost => "ButtonVariant::Ghost",
        ButtonVariant::Destructive => "ButtonVariant::Destructive",
        ButtonVariant::Link => "ButtonVariant::Link",
    }
}

const fn size_label(size: ButtonSize) -> &'static str {
    match size {
        ButtonSize::Xs => "xs (24px)",
        ButtonSize::Sm => "sm (28px)",
        ButtonSize::Default => "default (32px)",
        ButtonSize::Lg => "lg (36px)",
        ButtonSize::IconXs => "icon-xs",
        ButtonSize::IconSm => "icon-sm",
        ButtonSize::Icon => "icon",
        ButtonSize::IconLg => "icon-lg",
    }
}

const fn size_rust(size: ButtonSize) -> &'static str {
    match size {
        ButtonSize::Default => "ButtonSize::Default",
        ButtonSize::Xs => "ButtonSize::Xs",
        ButtonSize::Sm => "ButtonSize::Sm",
        ButtonSize::Lg => "ButtonSize::Lg",
        ButtonSize::Icon => "ButtonSize::Icon",
        ButtonSize::IconXs => "ButtonSize::IconXs",
        ButtonSize::IconSm => "ButtonSize::IconSm",
        ButtonSize::IconLg => "ButtonSize::IconLg",
    }
}

const fn is_icon_only(size: ButtonSize) -> bool {
    matches!(
        size,
        ButtonSize::IconXs | ButtonSize::IconSm | ButtonSize::Icon | ButtonSize::IconLg
    )
}

/// `zenui::shadcn::Button` 交互式工作台页面。
#[component]
pub fn ButtonPage() -> MountResult<MountPlan> {
    let variant = signal(ButtonVariant::Default);
    let size = signal(ButtonSize::Default);
    let disabled = signal(false);
    let focusable_when_disabled = signal(false);
    let pending = signal(false);
    let invalid = signal(false);
    let has_popup = signal(false);
    let icon_mode = signal(PlaygroundIcon::InlineStart);
    let activations = signal(0u32);

    let form_draft = signal(String::from("ZenUI B02"));
    let form_submits = signal(0u32);
    let form_resets = signal(0u32);
    let poly_clicks = signal(0u32);

    let activation_text = memo(move || format!("Activated {} times", activations.get()));
    let form_status = memo(move || {
        format!(
            "Submits: {} · Resets: {} · Draft: \"{}\"",
            form_submits.get(),
            form_resets.get(),
            form_draft.get()
        )
    });
    let poly_status = memo(move || format!("Polymorphic activations: {}", poly_clicks.get()));

    let snippet = memo(move || {
        let v = variant.get();
        let s = size.get();
        let mut attrs = Vec::new();
        if v != ButtonVariant::Default {
            attrs.push(format!("variant={{{}}}", variant_rust(v)));
        }
        if s != ButtonSize::Default {
            attrs.push(format!("size={{{}}}", size_rust(s)));
        }
        if disabled.get() {
            attrs.push(String::from("disabled={true}"));
        }
        if focusable_when_disabled.get() {
            attrs.push(String::from("focusable_when_disabled={true}"));
        }
        if pending.get() {
            attrs.push(String::from("pending={true}"));
        }
        if invalid.get() {
            attrs.push(String::from("aria:invalid={true}"));
        }
        if has_popup.get() {
            attrs.push(String::from("aria:haspopup=\"menu\""));
        }
        if is_icon_only(s) {
            attrs.push(String::from("aria:label=\"Deploy\""));
        }
        let head = if attrs.is_empty() {
            String::from("<Button>")
        } else {
            format!("<Button {}>", attrs.join(" "))
        };
        let body = if pending.get() {
            if is_icon_only(s) {
                "<icon glyph={zenui::icons::LOADER_2} class=\"animate-spin\" />"
            } else {
                "<icon glyph={zenui::icons::LOADER_2} data:icon=\"inline-start\" class=\"animate-spin\" /> \"Saving...\""
            }
        } else if is_icon_only(s) {
            "<icon glyph={zenui::icons::SEND} />"
        } else {
            match icon_mode.get() {
                PlaygroundIcon::None => "\"Deploy\"",
                PlaygroundIcon::InlineStart => {
                    "<icon glyph={zenui::icons::SEND} data:icon=\"inline-start\" /> \"Deploy\""
                }
                PlaygroundIcon::InlineEnd => {
                    "\"Deploy\" <icon glyph={zenui::icons::ARROW_RIGHT} data:icon=\"inline-end\" />"
                }
            }
        };
        format!("{head} {body} </Button>")
    });

    view! {
        <GalleryPageScroll>
            // 1. Interactive Playground + Live Code Inspector
                <view class="flex flex-col gap-4 p-5 rounded-xl border border-border bg-card text-card-foreground">
                    <view class="flex flex-row items-center justify-between gap-3 bg-transparent">
                        <view class="flex flex-col gap-0.5 bg-transparent">
                            <text class="text-sm font-semibold text-foreground">"Interactive Playground"</text>
                            <text class="text-xs text-muted-foreground">"Toggle variant, size, disabled, focusable_when_disabled, pending, aria:invalid & aria:haspopup"</text>
                        </view>
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <text class="text-xs font-mono text-muted-foreground">{activation_text}</text>
                            <Button
                                aria:label="Reset playground counter"
                                variant={ButtonVariant::Ghost}
                                size={ButtonSize::Xs}
                                on:click={move || activations.set(0)}
                            >
                                "Reset"
                            </Button>
                        </view>
                    </view>

                    <view class="flex flex-row flex-wrap gap-4 bg-transparent">
                        <view class="flex-1 min-w-[280px] min-h-[148px] flex flex-col items-center justify-center gap-3 p-6 rounded-lg border border-border bg-background">
                            <PlaygroundPreview
                                variant={variant}
                                size={size}
                                disabled={disabled}
                                focusable_when_disabled={focusable_when_disabled}
                                pending={pending}
                                invalid={invalid}
                                has_popup={has_popup}
                                icon_mode={icon_mode}
                                activations={activations}
                            />
                            <text class="text-[11px] text-muted-foreground">
                                "Press Space (depresses on keydown, activates on keyup; Escape cancels) or Enter"
                            </text>
                        </view>

                        <view class="w-[340px] max-w-full shrink-0 flex flex-col gap-2 p-3.5 rounded-lg border border-border bg-muted/40">
                            <text class="text-xs font-semibold text-muted-foreground">"Generated view! Snippet"</text>
                            <view dir="ltr" class="bg-transparent">
                                <text class="text-xs font-mono text-foreground wrap-break-word">{snippet}</text>
                            </view>
                        </view>
                    </view>

                    <Separator />

                    <view class="flex flex-col gap-3 bg-transparent">
                        <view class="flex flex-row flex-wrap items-center gap-1.5 bg-transparent">
                            <text class="w-16 text-xs font-medium text-muted-foreground">"Variant"</text>
                            <VariantPicker variant={variant} />
                        </view>

                        <view class="flex flex-row flex-wrap items-center gap-1.5 bg-transparent">
                            <text class="w-16 text-xs font-medium text-muted-foreground">"Size"</text>
                            <SizePicker size={size} />
                        </view>

                        <view class="flex flex-row flex-wrap items-center gap-1.5 bg-transparent">
                            <text class="w-16 text-xs font-medium text-muted-foreground">"Icon"</text>
                            <IconModePicker icon_mode={icon_mode} />
                        </view>

                        <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                            <text class="w-16 text-xs font-medium text-muted-foreground">"States"</text>
                            <StateToggle label="Disabled" value={disabled} />
                            <StateToggle label="Focusable Disabled" value={focusable_when_disabled} />
                            <StateToggle label="Pending (1s announce)" value={pending} />
                            <StateToggle label="aria:invalid" value={invalid} />
                            <StateToggle label="aria:haspopup" value={has_popup} />
                        </view>
                    </view>
                </view>

                // 2. All 6 Variants × States Matrix
                <view class="flex flex-col gap-4 p-5 rounded-xl border border-border bg-card text-card-foreground">
                    <view class="flex flex-col gap-0.5 bg-transparent">
                        <text class="text-sm font-semibold text-foreground">"Variants & States Matrix"</text>
                        <text class="text-xs text-muted-foreground">"All 6 shadcn nova variants across default, aria:invalid, hard disabled, focusable_when_disabled, and pending"</text>
                    </view>

                    <view class="flex flex-col gap-2.5 bg-transparent">
                        <VariantMatrixRows />
                    </view>
                </view>

                // 3. All 8 Sizes + Button Group Context
                <view class="flex flex-col gap-4 p-5 rounded-xl border border-border bg-card text-card-foreground">
                    <view class="flex flex-col gap-0.5 bg-transparent">
                        <text class="text-sm font-semibold text-foreground">"Sizes & Button Group"</text>
                        <text class="text-xs text-muted-foreground">"4 text heights (24 / 28 / 32 / 36px), 4 square icon sizes, and in-data-[slot=button-group]:rounded-control"</text>
                    </view>

                    <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                        <Button size={ButtonSize::Xs}>"Extra Small"</Button>
                        <Button size={ButtonSize::Sm}>"Small"</Button>
                        <Button size={ButtonSize::Default}>"Default"</Button>
                        <Button size={ButtonSize::Lg}>"Large"</Button>
                        <Separator orientation={zenui::ui::SeparatorOrientation::Vertical} class="h-6" />
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::IconXs} aria:label="Icon XS">
                            <icon glyph={zenui::icons::PLUS} />
                        </Button>
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::IconSm} aria:label="Icon SM">
                            <icon glyph={zenui::icons::PLUS} />
                        </Button>
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::Icon} aria:label="Icon Default">
                            <icon glyph={zenui::icons::PLUS} />
                        </Button>
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::IconLg} aria:label="Icon LG">
                            <icon glyph={zenui::icons::PLUS} />
                        </Button>
                    </view>

                    <view class="flex flex-row items-center gap-3 pt-1 bg-transparent">
                        <text class="text-xs text-muted-foreground">"Inside data-slot=\"button-group\":"</text>
                        <view data:slot="button-group" class="flex flex-row items-center gap-1.5 bg-transparent">
                            <Button variant={ButtonVariant::Outline} size={ButtonSize::Xs}>"Prev"</Button>
                            <Button variant={ButtonVariant::Outline} size={ButtonSize::Xs}>"Today"</Button>
                            <Button variant={ButtonVariant::Outline} size={ButtonSize::Xs}>"Next"</Button>
                        </view>
                    </view>
                </view>

                // 4. Icons, Optical Padding & RTL Mirroring
                <view class="flex flex-col gap-4 p-5 rounded-xl border border-border bg-card text-card-foreground">
                    <view class="flex flex-col gap-0.5 bg-transparent">
                        <text class="text-sm font-semibold text-foreground">"Icons, Optical Padding & RTL"</text>
                        <text class="text-xs text-muted-foreground">"Logical ps-*/pe-* spacing via data:icon=\"inline-start|end\", automatic icon sizing vs explicit class=\"size-6\", and rtl:-scale-x-100"</text>
                    </view>

                    <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                        <Button variant={ButtonVariant::Default}>
                            <icon glyph={zenui::icons::SEND} data:icon="inline-start" />
                            "Send Message"
                        </Button>
                        <Button variant={ButtonVariant::Outline}>
                            "Continue"
                            <icon glyph={zenui::icons::ARROW_RIGHT} data:icon="inline-end" />
                        </Button>
                        <Button variant={ButtonVariant::Secondary} size={ButtonSize::Sm}>
                            <icon glyph={zenui::icons::CHECK} data:icon="inline-start" />
                            "Auto 14px Icon"
                        </Button>
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::Lg}>
                            <icon glyph={zenui::icons::STAR} data:icon="inline-start" class="size-6 text-primary" />
                            "Explicit size-6"
                        </Button>
                        <Button variant={ButtonVariant::Destructive}>
                            <icon glyph={zenui::icons::TRASH_2} data:icon="inline-start" />
                            "Delete Item"
                        </Button>
                    </view>
                </view>

                // 5. Native Form Integration & Polymorphic render / button_variants_part
                <view class="flex flex-row flex-wrap gap-4 bg-transparent">
                    <view class="flex-1 min-w-[320px] flex flex-col gap-3 p-5 rounded-xl border border-border bg-card text-card-foreground">
                        <view class="flex flex-col gap-0.5 bg-transparent">
                            <text class="text-sm font-semibold text-foreground">"Native Form Integration"</text>
                            <text class="text-xs text-muted-foreground">"Default ButtonType::Button never submits; Submit and Reset drive ancestor <form> natively"</text>
                        </view>

                        <form
                            class="flex flex-col gap-3 bg-transparent"
                            on:submit={move |_| form_submits.set(form_submits.get() + 1)}
                            on:reset={move |_| {
                                form_resets.set(form_resets.get() + 1);
                                form_draft.set(String::from("ZenUI B02"));
                            }}
                        >
                            <text-input
                                aria:label="Button form draft"
                                class="h-9 px-3 rounded-lg border border-input bg-background text-sm text-foreground"
                                value={form_draft}
                                on:input={move |ev: &mut InputEvent| form_draft.set(ev.value().to_owned())}
                            />
                            <view class="flex flex-row flex-wrap items-center gap-2 bg-transparent">
                                <Button aria:label="Form Submit Button" button_type={ButtonType::Submit}>
                                    <icon glyph={zenui::icons::CHECK} data:icon="inline-start" />
                                    "Submit"
                                </Button>
                                <Button
                                    aria:label="Form Reset Button"
                                    variant={ButtonVariant::Outline}
                                    button_type={ButtonType::Reset}
                                >
                                    "Reset"
                                </Button>
                                <Button
                                    aria:label="Form Plain Button"
                                    variant={ButtonVariant::Secondary}
                                    button_type={ButtonType::Button}
                                >
                                    "No-op (type=button)"
                                </Button>
                            </view>
                        </form>
                        <text class="text-xs font-mono text-muted-foreground">{form_status}</text>
                    </view>

                    <view class="flex-1 min-w-[320px] flex flex-col gap-3 p-5 rounded-xl border border-border bg-card text-card-foreground">
                        <view class="flex flex-col gap-0.5 bg-transparent">
                            <text class="text-sm font-semibold text-foreground">"Polymorphic render & button_variants_part"</text>
                            <text class="text-xs text-muted-foreground">"Render as <text role=\"link\"> (Enter-only) or style any element directly via button_variants_part"</text>
                        </view>

                        <view class="flex flex-row flex-wrap items-center gap-2.5 bg-transparent">
                            <Button
                                aria:label="Polymorphic Link Button"
                                variant={ButtonVariant::Outline}
                                render={|part| view! { <text role="link" part={part} /> }}
                                on:click={move |_| poly_clicks.set(poly_clicks.get() + 1)}
                            >
                                "Render as Link"
                                <icon glyph={zenui::icons::EXTERNAL_LINK} data:icon="inline-end" />
                            </Button>

                            <Button
                                aria:label="Polymorphic View Button"
                                variant={ButtonVariant::Secondary}
                                render={|part| view! { <view part={part} /> }}
                                on:click={move |_| poly_clicks.set(poly_clicks.get() + 1)}
                            >
                                "Render as <view>"
                            </Button>

                            <text
                                role="link"
                                aria:label="Direct Part Link"
                                tab-index={0}
                                part={button_variants_part(ButtonVariant::Link, ButtonSize::Default)}
                                on:click={move |_| poly_clicks.set(poly_clicks.get() + 1)}
                            >
                                "button_variants_part"
                            </text>
                        </view>
                        <text class="text-xs font-mono text-muted-foreground">{poly_status}</text>
                    </view>
                </view>
        </GalleryPageScroll>
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "playground passes reactive control signals into the preview slot"
)]
#[component]
fn PlaygroundPreview(
    variant: Signal<ButtonVariant>,
    size: Signal<ButtonSize>,
    disabled: Signal<bool>,
    focusable_when_disabled: Signal<bool>,
    pending: Signal<bool>,
    invalid: Signal<bool>,
    has_popup: Signal<bool>,
    icon_mode: Signal<PlaygroundIcon>,
    activations: Signal<u32>,
) -> MountResult<MountPlan> {
    let mut nodes = Vec::new();
    for v in ButtonVariant::ALL {
        for s in ButtonSize::ALL {
            let active = memo(move || variant.get() == v && size.get() == s);
            nodes.push(zenui::view::show(
                active,
                move || {
                    let icon_only = is_icon_only(s);
                    let show_start = memo(move || {
                        !pending.get()
                            && !icon_only
                            && icon_mode.get() == PlaygroundIcon::InlineStart
                    });
                    let show_end = memo(move || {
                        !pending.get()
                            && !icon_only
                            && icon_mode.get() == PlaygroundIcon::InlineEnd
                    });
                    let show_only_icon = memo(move || !pending.get() && icon_only);
                    let show_pending_icon_only = memo(move || pending.get() && icon_only);
                    let show_pending_labeled = memo(move || pending.get() && !icon_only);
                    let show_text = memo(move || !icon_only);
                    let label_text = memo(move || {
                        if pending.get() {
                            String::from("Saving...")
                        } else {
                            String::from("Deploy")
                        }
                    });
                    let popup_attr = memo(move || {
                        if has_popup.get() {
                            String::from("menu")
                        } else {
                            String::new()
                        }
                    });
                    view! {
                        <Button
                            aria:label="Playground target button"
                            variant={v}
                            size={s}
                            disabled={disabled}
                            focusable_when_disabled={focusable_when_disabled}
                            pending={pending}
                            aria:invalid={invalid}
                            aria:haspopup={popup_attr}
                            on:click={move |_| activations.set(activations.get() + 1)}
                        >
                            <Show when={show_pending_icon_only}>
                                <icon glyph={zenui::icons::LOADER_2} class="animate-spin" />
                            </Show>
                            <Show when={show_pending_labeled}>
                                <icon glyph={zenui::icons::LOADER_2} data:icon="inline-start" class="animate-spin" />
                            </Show>
                            <Show when={show_only_icon}>
                                <icon glyph={zenui::icons::SEND} />
                            </Show>
                            <Show when={show_start}>
                                <icon glyph={zenui::icons::SEND} data:icon="inline-start" />
                            </Show>
                            <Show when={show_text}>
                                <text>{label_text}</text>
                            </Show>
                            <Show when={show_end}>
                                <icon glyph={zenui::icons::ARROW_RIGHT} data:icon="inline-end" />
                            </Show>
                        </Button>
                    }
                },
                None,
            ));
        }
    }
    Ok(MountPlan::new(nodes))
}

#[component]
fn VariantPicker(variant: Signal<ButtonVariant>) -> MountResult<MountPlan> {
    let mut nodes = Vec::with_capacity(ButtonVariant::ALL.len());
    for candidate in ButtonVariant::ALL {
        let selected = memo(move || variant.get() == candidate);
        let label = format!("Select variant {}", candidate.as_str());
        let text = variant_label(candidate);
        nodes.push(zenui::view::component("VariantOption", move || {
            view! {
                <Button
                    aria:label={once(label.clone())}
                    variant={ButtonVariant::Outline}
                    size={ButtonSize::Xs}
                    class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                    aria:pressed={selected}
                    on:click={move || variant.set(candidate)}
                >
                    {text}
                </Button>
            }
        }));
    }
    Ok(MountPlan::new(nodes))
}

#[component]
fn SizePicker(size: Signal<ButtonSize>) -> MountResult<MountPlan> {
    let mut nodes = Vec::with_capacity(ButtonSize::ALL.len());
    for candidate in ButtonSize::ALL {
        let selected = memo(move || size.get() == candidate);
        let label = format!("Select size {}", candidate.as_str());
        let text = size_label(candidate);
        nodes.push(zenui::view::component("SizeOption", move || {
            view! {
                <Button
                    aria:label={once(label.clone())}
                    variant={ButtonVariant::Outline}
                    size={ButtonSize::Xs}
                    class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                    aria:pressed={selected}
                    on:click={move || size.set(candidate)}
                >
                    {text}
                </Button>
            }
        }));
    }
    Ok(MountPlan::new(nodes))
}

#[component]
fn IconModePicker(icon_mode: Signal<PlaygroundIcon>) -> MountResult<MountPlan> {
    let modes = [
        PlaygroundIcon::None,
        PlaygroundIcon::InlineStart,
        PlaygroundIcon::InlineEnd,
    ];
    let mut nodes = Vec::with_capacity(modes.len());
    for candidate in modes {
        let selected = memo(move || icon_mode.get() == candidate);
        let label = format!("Select icon mode {}", candidate.label());
        let text = candidate.label();
        nodes.push(zenui::view::component("IconModeOption", move || {
            view! {
                <Button
                    aria:label={once(label.clone())}
                    variant={ButtonVariant::Outline}
                    size={ButtonSize::Xs}
                    class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
                    aria:pressed={selected}
                    on:click={move || icon_mode.set(candidate)}
                >
                    {text}
                </Button>
            }
        }));
    }
    Ok(MountPlan::new(nodes))
}

#[component]
fn StateToggle(label: &'static str, value: Signal<bool>) -> MountResult<MountPlan> {
    let aria = format!("Toggle {label}");
    view! {
        <Button
            aria:label={once(aria)}
            variant={ButtonVariant::Outline}
            size={ButtonSize::Xs}
            class="aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
            aria:pressed={value}
            on:click={move || value.set(!value.get())}
        >
            {label}
        </Button>
    }
}

#[component]
fn VariantMatrixRows() -> MountResult<MountPlan> {
    let mut rows = Vec::with_capacity(ButtonVariant::ALL.len());
    for v in ButtonVariant::ALL {
        let name = variant_label(v);
        rows.push(zenui::view::component("VariantRow", move || {
            view! {
                <view class="flex flex-row flex-wrap items-center gap-3 py-2 border-b border-border/60 last:border-b-0 bg-transparent">
                    <text class="w-24 text-xs font-medium text-muted-foreground">{name}</text>
                    <Button variant={v}>{name}</Button>
                    <Button variant={v} aria:invalid={true}>"Invalid"</Button>
                    <Button variant={v} disabled={true}>"Disabled"</Button>
                    <Button variant={v} disabled={true} focusable_when_disabled={true}>"Focusable Disabled"</Button>
                    <Button variant={v} pending={true}>
                        <icon glyph={zenui::icons::LOADER_2} data:icon="inline-start" class="animate-spin" />
                        "Pending"
                    </Button>
                </view>
            }
        }));
    }
    Ok(MountPlan::new(rows))
}
