//! Lucide 图标可见交互页：搜索、分类筛选、尺寸/描边/RTL 实时切换、右侧检查器与
//! 与 `zenui::shadcn::Button` 联动的 "In Button" 实时预览。

use zenui::prelude::*;
use zenui::shadcn::{Button, ButtonSize, ButtonVariant};
use zenui::view::component;
use zenui_render::BuiltinIcon;

use crate::{CUSTOM_MARK_ICON, CUSTOM_MARK_PATHS};

/// shadcn 核心 UI 组件直接引用的 17 个基础图标。
const SHADCN_CORE_ICONS: &[&str] = &[
    "arrow-down",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "circle-check",
    "copy",
    "info",
    "loader-2",
    "minus",
    "more-horizontal",
    "octagon-x",
    "panel-left",
    "search",
    "triangle-alert",
    "x",
];

fn is_shadcn_core(icon: BuiltinIcon) -> bool {
    SHADCN_CORE_ICONS.contains(&icon.name())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IconFilter {
    All,
    ShadcnCore,
    Directional,
}

impl IconFilter {
    fn matches(self, icon: BuiltinIcon) -> bool {
        match self {
            Self::All => true,
            Self::ShadcnCore => is_shadcn_core(icon),
            Self::Directional => icon.is_directional(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IconSize {
    Px16,
    Px20,
    Px24,
    Px32,
}

impl IconSize {
    const fn class(self) -> &'static str {
        match self {
            Self::Px16 => "size-4",
            Self::Px20 => "size-5",
            Self::Px24 => "size-6",
            Self::Px32 => "size-8",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StrokePreset {
    Thin,
    Regular,
    Bold,
}

impl StrokePreset {
    const fn class(self) -> &'static str {
        match self {
            Self::Thin => "stroke-[1.5]",
            Self::Regular => "stroke-2",
            Self::Bold => "stroke-[2.5]",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Thin => "1.5",
            Self::Regular => "2.0",
            Self::Bold => "2.5",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SelectedIcon {
    Builtin(BuiltinIcon),
    CustomMark,
}

impl SelectedIcon {
    const fn name(self) -> &'static str {
        match self {
            Self::Builtin(icon) => icon.name(),
            Self::CustomMark => CUSTOM_MARK_ICON,
        }
    }

    const fn is_directional(self) -> bool {
        match self {
            Self::Builtin(icon) => icon.is_directional(),
            Self::CustomMark => false,
        }
    }

    fn is_core(self) -> bool {
        match self {
            Self::Builtin(icon) => is_shadcn_core(icon),
            Self::CustomMark => false,
        }
    }

    fn path_count(self) -> usize {
        match self {
            Self::Builtin(icon) => icon.shape().paths().len(),
            Self::CustomMark => CUSTOM_MARK_PATHS.len(),
        }
    }
}

fn matches_normalized_query(icon: BuiltinIcon, needle_lower: &str, filter: IconFilter) -> bool {
    if !filter.matches(icon) {
        return false;
    }
    if needle_lower.is_empty() {
        return true;
    }
    icon.name().contains(needle_lower)
}

fn pressed_pill_sheet() -> &'static Sheet {
    recipe!(
        "aria-pressed:bg-primary aria-pressed:text-primary-foreground aria-pressed:border-primary"
    )
}

fn symmetric_icon_sheet(size: IconSize, stroke: StrokePreset) -> SheetRef {
    SheetRef::new(match (size, stroke) {
        (IconSize::Px16, StrokePreset::Thin) => recipe!("size-4 stroke-[1.5]"),
        (IconSize::Px16, StrokePreset::Regular) => recipe!("size-4 stroke-2"),
        (IconSize::Px16, StrokePreset::Bold) => recipe!("size-4 stroke-[2.5]"),
        (IconSize::Px20, StrokePreset::Thin) => recipe!("size-5 stroke-[1.5]"),
        (IconSize::Px20, StrokePreset::Regular) => recipe!("size-5 stroke-2"),
        (IconSize::Px20, StrokePreset::Bold) => recipe!("size-5 stroke-[2.5]"),
        (IconSize::Px24, StrokePreset::Thin) => recipe!("size-6 stroke-[1.5]"),
        (IconSize::Px24, StrokePreset::Regular) => recipe!("size-6 stroke-2"),
        (IconSize::Px24, StrokePreset::Bold) => recipe!("size-6 stroke-[2.5]"),
        (IconSize::Px32, StrokePreset::Thin) => recipe!("size-8 stroke-[1.5]"),
        (IconSize::Px32, StrokePreset::Regular) => recipe!("size-8 stroke-2"),
        (IconSize::Px32, StrokePreset::Bold) => recipe!("size-8 stroke-[2.5]"),
    })
}

fn directional_icon_sheet(size: IconSize, stroke: StrokePreset, rtl_preview: bool) -> SheetRef {
    SheetRef::new(match (size, stroke, rtl_preview) {
        (IconSize::Px16, StrokePreset::Thin, true) => recipe!("size-4 stroke-[1.5] -scale-x-100"),
        (IconSize::Px16, StrokePreset::Regular, true) => recipe!("size-4 stroke-2 -scale-x-100"),
        (IconSize::Px16, StrokePreset::Bold, true) => recipe!("size-4 stroke-[2.5] -scale-x-100"),
        (IconSize::Px20, StrokePreset::Thin, true) => recipe!("size-5 stroke-[1.5] -scale-x-100"),
        (IconSize::Px20, StrokePreset::Regular, true) => recipe!("size-5 stroke-2 -scale-x-100"),
        (IconSize::Px20, StrokePreset::Bold, true) => recipe!("size-5 stroke-[2.5] -scale-x-100"),
        (IconSize::Px24, StrokePreset::Thin, true) => recipe!("size-6 stroke-[1.5] -scale-x-100"),
        (IconSize::Px24, StrokePreset::Regular, true) => recipe!("size-6 stroke-2 -scale-x-100"),
        (IconSize::Px24, StrokePreset::Bold, true) => recipe!("size-6 stroke-[2.5] -scale-x-100"),
        (IconSize::Px32, StrokePreset::Thin, true) => recipe!("size-8 stroke-[1.5] -scale-x-100"),
        (IconSize::Px32, StrokePreset::Regular, true) => recipe!("size-8 stroke-2 -scale-x-100"),
        (IconSize::Px32, StrokePreset::Bold, true) => recipe!("size-8 stroke-[2.5] -scale-x-100"),
        (IconSize::Px16, StrokePreset::Thin, false) => {
            recipe!("size-4 stroke-[1.5] rtl:-scale-x-100")
        }
        (IconSize::Px16, StrokePreset::Regular, false) => {
            recipe!("size-4 stroke-2 rtl:-scale-x-100")
        }
        (IconSize::Px16, StrokePreset::Bold, false) => {
            recipe!("size-4 stroke-[2.5] rtl:-scale-x-100")
        }
        (IconSize::Px20, StrokePreset::Thin, false) => {
            recipe!("size-5 stroke-[1.5] rtl:-scale-x-100")
        }
        (IconSize::Px20, StrokePreset::Regular, false) => {
            recipe!("size-5 stroke-2 rtl:-scale-x-100")
        }
        (IconSize::Px20, StrokePreset::Bold, false) => {
            recipe!("size-5 stroke-[2.5] rtl:-scale-x-100")
        }
        (IconSize::Px24, StrokePreset::Thin, false) => {
            recipe!("size-6 stroke-[1.5] rtl:-scale-x-100")
        }
        (IconSize::Px24, StrokePreset::Regular, false) => {
            recipe!("size-6 stroke-2 rtl:-scale-x-100")
        }
        (IconSize::Px24, StrokePreset::Bold, false) => {
            recipe!("size-6 stroke-[2.5] rtl:-scale-x-100")
        }
        (IconSize::Px32, StrokePreset::Thin, false) => {
            recipe!("size-8 stroke-[1.5] rtl:-scale-x-100")
        }
        (IconSize::Px32, StrokePreset::Regular, false) => {
            recipe!("size-8 stroke-2 rtl:-scale-x-100")
        }
        (IconSize::Px32, StrokePreset::Bold, false) => {
            recipe!("size-8 stroke-[2.5] rtl:-scale-x-100")
        }
    })
}

fn hero_icon_sheet(stroke: StrokePreset, directional: bool, rtl_preview: bool) -> SheetRef {
    SheetRef::new(match (stroke, directional, rtl_preview) {
        (StrokePreset::Thin, false, _) => recipe!("size-12 stroke-[1.5]"),
        (StrokePreset::Regular, false, _) => recipe!("size-12 stroke-2"),
        (StrokePreset::Bold, false, _) => recipe!("size-12 stroke-[2.5]"),
        (StrokePreset::Thin, true, true) => recipe!("size-12 stroke-[1.5] -scale-x-100"),
        (StrokePreset::Regular, true, true) => recipe!("size-12 stroke-2 -scale-x-100"),
        (StrokePreset::Bold, true, true) => recipe!("size-12 stroke-[2.5] -scale-x-100"),
        (StrokePreset::Thin, true, false) => recipe!("size-12 stroke-[1.5] rtl:-scale-x-100"),
        (StrokePreset::Regular, true, false) => recipe!("size-12 stroke-2 rtl:-scale-x-100"),
        (StrokePreset::Bold, true, false) => recipe!("size-12 stroke-[2.5] rtl:-scale-x-100"),
    })
}

fn inspector_preview_icon_sheet(
    size: IconSize,
    stroke: StrokePreset,
    directional: bool,
    rtl_preview: bool,
) -> SheetRef {
    if directional {
        directional_icon_sheet(size, stroke, rtl_preview)
    } else {
        symmetric_icon_sheet(size, stroke)
    }
}

/// 图标展示与实时交互检查页。
#[component]
pub fn IconsPage() -> MountResult<MountPlan> {
    let query = signal(String::new());
    let filter = signal(IconFilter::All);
    let size = signal(IconSize::Px24);
    let stroke = signal(StrokePreset::Regular);
    let rtl_preview = signal(false);
    let selected = signal(SelectedIcon::Builtin(BuiltinIcon::ChevronRight));

    let all_label = format!("All ({})", BuiltinIcon::ALL.len());
    let core_label = format!("shadcn Core ({})", SHADCN_CORE_ICONS.len());
    let directional_count = BuiltinIcon::ALL
        .iter()
        .filter(|icon| icon.is_directional())
        .count();
    let directional_label = format!("Directional ({directional_count})");

    let has_query = memo(move || !query.get().is_empty());
    let summary = memo(move || {
        let needle = query.get().trim().to_ascii_lowercase();
        let f = filter.get();
        let count = BuiltinIcon::ALL
            .iter()
            .filter(|&&icon| matches_normalized_query(icon, &needle, f))
            .count();
        format!(
            "Showing {count} of {} Lucide icons + 1 custom SVG icon",
            BuiltinIcon::ALL.len()
        )
    });

    view! {
        <view class="w-full h-full flex flex-col gap-4 min-h-0 bg-transparent">
            <view class="flex flex-col gap-3 shrink-0 p-4 rounded-xl border border-border bg-card text-card-foreground">
                <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                    <view class="flex flex-row items-center gap-2 flex-1 min-w-[240px] px-3 h-9 rounded-lg border border-input bg-background focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50">
                        <icon name="search" class="size-4 stroke-2 text-muted-foreground" />
                        <text-input
                            aria:label="Filter icons"
                            placeholder="Filter icons by kebab-case name (e.g. chevron, loader, alert)..."
                            class="border-0 p-0 bg-transparent outline-none text-sm text-foreground placeholder:text-muted-foreground"
                            value={query}
                            on:input={move |event: &mut InputEvent| query.set(event.value().to_owned())}
                        />
                        <Show when={has_query}>
                            <Button
                                aria:label="Clear search"
                                variant={ButtonVariant::Ghost}
                                size={ButtonSize::IconXs}
                                on:click={move || query.set(String::new())}
                            >
                                <icon name="x" />
                            </Button>
                        </Show>
                    </view>

                    <view class="flex flex-row items-center gap-1.5 bg-transparent">
                        <Button
                            aria:label="Filter all icons"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            class={pressed_pill_sheet()}
                            aria:pressed={memo(move || filter.get() == IconFilter::All)}
                            on:click={move || filter.set(IconFilter::All)}
                        >
                            <text>{once(all_label)}</text>
                        </Button>
                        <Button
                            aria:label="Filter shadcn core icons"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            class={pressed_pill_sheet()}
                            aria:pressed={memo(move || filter.get() == IconFilter::ShadcnCore)}
                            on:click={move || filter.set(IconFilter::ShadcnCore)}
                        >
                            <text>{once(core_label)}</text>
                        </Button>
                        <Button
                            aria:label="Filter directional icons"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            class={pressed_pill_sheet()}
                            aria:pressed={memo(move || filter.get() == IconFilter::Directional)}
                            on:click={move || filter.set(IconFilter::Directional)}
                        >
                            <text>{once(directional_label)}</text>
                        </Button>
                    </view>
                </view>

                <view class="flex flex-row flex-wrap items-center justify-between gap-3 bg-transparent">
                    <view class="flex flex-row flex-wrap items-center gap-4 bg-transparent">
                        <view class="flex flex-row items-center gap-1.5 bg-transparent">
                            <text class="text-xs font-medium text-muted-foreground">"Size"</text>
                            <Button
                                aria:label="Size 16px"
                                variant={ButtonVariant::Outline}
                                size={ButtonSize::Xs}
                                class={pressed_pill_sheet()}
                                aria:pressed={memo(move || size.get() == IconSize::Px16)}
                                on:click={move || size.set(IconSize::Px16)}
                            >"16"</Button>
                            <Button
                                aria:label="Size 20px"
                                variant={ButtonVariant::Outline}
                                size={ButtonSize::Xs}
                                class={pressed_pill_sheet()}
                                aria:pressed={memo(move || size.get() == IconSize::Px20)}
                                on:click={move || size.set(IconSize::Px20)}
                            >"20"</Button>
                            <Button
                                aria:label="Size 24px"
                                variant={ButtonVariant::Outline}
                                size={ButtonSize::Xs}
                                class={pressed_pill_sheet()}
                                aria:pressed={memo(move || size.get() == IconSize::Px24)}
                                on:click={move || size.set(IconSize::Px24)}
                            >"24"</Button>
                            <Button
                                aria:label="Size 32px"
                                variant={ButtonVariant::Outline}
                                size={ButtonSize::Xs}
                                class={pressed_pill_sheet()}
                                aria:pressed={memo(move || size.get() == IconSize::Px32)}
                                on:click={move || size.set(IconSize::Px32)}
                            >"32"</Button>
                        </view>

                        <view class="flex flex-row items-center gap-1.5 bg-transparent">
                            <text class="text-xs font-medium text-muted-foreground">"Stroke"</text>
                            <Button
                                aria:label="Stroke 1.5"
                                variant={ButtonVariant::Outline}
                                size={ButtonSize::Xs}
                                class={pressed_pill_sheet()}
                                aria:pressed={memo(move || stroke.get() == StrokePreset::Thin)}
                                on:click={move || stroke.set(StrokePreset::Thin)}
                            >"1.5"</Button>
                            <Button
                                aria:label="Stroke 2.0"
                                variant={ButtonVariant::Outline}
                                size={ButtonSize::Xs}
                                class={pressed_pill_sheet()}
                                aria:pressed={memo(move || stroke.get() == StrokePreset::Regular)}
                                on:click={move || stroke.set(StrokePreset::Regular)}
                            >"2.0"</Button>
                            <Button
                                aria:label="Stroke 2.5"
                                variant={ButtonVariant::Outline}
                                size={ButtonSize::Xs}
                                class={pressed_pill_sheet()}
                                aria:pressed={memo(move || stroke.get() == StrokePreset::Bold)}
                                on:click={move || stroke.set(StrokePreset::Bold)}
                            >"2.5"</Button>
                        </view>

                        <Button
                            aria:label="Toggle RTL mirror preview"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            class={pressed_pill_sheet()}
                            aria:pressed={rtl_preview}
                            on:click={move || rtl_preview.set(!rtl_preview.get())}
                        >
                            <icon name="arrow-left-right" data:icon="inline-start" />
                            <text>{move || if rtl_preview.get() { "Mirror: Forced".to_owned() } else { "Mirror: Auto (:dir(rtl))".to_owned() }}</text>
                        </Button>
                    </view>

                    <text class="text-xs text-muted-foreground">{summary}</text>
                </view>
            </view>

            <view class="flex-1 flex flex-row gap-4 min-h-0 bg-transparent">
                <view class="flex-1 min-w-0 min-h-0 overflow-y-auto bg-transparent">
                    <view class="flex flex-col gap-5 p-1 pe-4 pb-4 bg-transparent">
                        <view class="flex flex-row flex-wrap gap-2.5 bg-transparent">
                            <BuiltinIconGrid
                                query={query}
                                filter={filter}
                                size={size}
                                stroke={stroke}
                                rtl_preview={rtl_preview}
                                selected={selected}
                            />
                        </view>

                        <view class="flex flex-col gap-2.5 pt-3 border-t border-border bg-transparent">
                            <text class="text-xs font-semibold text-muted-foreground">"Custom SVG Registry + Stroked Dot / Stroke-0 Check"</text>
                            <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                                <button
                                    aria:label="Select custom app-mark icon"
                                    class="w-[152px] min-h-[88px] flex flex-col items-center justify-center gap-2 p-2 rounded-lg border border-border bg-card text-card-foreground hover:bg-muted aria-pressed:border-primary aria-pressed:bg-accent cursor-pointer"
                                    aria:pressed={memo(move || selected.get() == SelectedIcon::CustomMark)}
                                    on:click={move || selected.set(SelectedIcon::CustomMark)}
                                >
                                    <icon
                                        name={CUSTOM_MARK_ICON}
                                        class={memo(move || symmetric_icon_sheet(size.get(), stroke.get()))}
                                    />
                                    <text class="text-xs font-mono text-muted-foreground">"app-mark (SVG)"</text>
                                </button>

                                <view class="flex flex-row items-center gap-4 px-4 py-2 min-h-[88px] rounded-lg border border-border bg-card">
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon name="info" class="size-6 stroke-2 text-info" />
                                        <text class="text-xs text-muted-foreground">"info dot"</text>
                                    </view>
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon name="triangle-alert" class="size-6 stroke-2 text-warning" />
                                        <text class="text-xs text-muted-foreground">"alert dot"</text>
                                    </view>
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon name="circle-check" class="size-6 stroke-2 text-success" />
                                        <text class="text-xs text-muted-foreground">"success"</text>
                                    </view>
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon name="check" class="size-6 stroke-0 text-foreground" />
                                        <text class="text-xs text-muted-foreground">"stroke-0"</text>
                                    </view>
                                </view>
                            </view>
                        </view>
                    </view>
                </view>

                <IconInspector
                    selected={selected}
                    size={size}
                    stroke={stroke}
                    rtl_preview={rtl_preview}
                />
            </view>
        </view>
    }
}

#[component]
fn BuiltinIconGrid(
    query: Signal<String>,
    filter: Signal<IconFilter>,
    size: Signal<IconSize>,
    stroke: Signal<StrokePreset>,
    rtl_preview: Signal<bool>,
    selected: Signal<SelectedIcon>,
) -> MountResult<MountPlan> {
    let normalized_query = memo(move || query.get().trim().to_ascii_lowercase());
    let symmetric_icon_class = memo(move || symmetric_icon_sheet(size.get(), stroke.get()));
    let directional_icon_class =
        memo(move || directional_icon_sheet(size.get(), stroke.get(), rtl_preview.get()));
    let selected_memo = memo(move || Some(selected.get()));
    let selected_selector = zenui::key_selector(selected_memo);
    let mut nodes = Vec::with_capacity(BuiltinIcon::ALL.len());
    for &icon in BuiltinIcon::ALL {
        let icon_class = if icon.is_directional() {
            directional_icon_class
        } else {
            symmetric_icon_class
        };
        let is_selected = selected_selector.watch(SelectedIcon::Builtin(icon));
        nodes.push(component("IconCard", move || {
            icon_card(
                icon,
                normalized_query,
                filter,
                icon_class,
                is_selected,
                selected,
            )
        }));
    }
    Ok(MountPlan::new(nodes))
}

fn icon_card(
    icon: BuiltinIcon,
    normalized_query: Memo<String>,
    filter: Signal<IconFilter>,
    icon_class: Memo<SheetRef>,
    is_selected: Signal<bool>,
    selected: Signal<SelectedIcon>,
) -> MountResult<MountPlan> {
    let visible =
        memo(move || matches_normalized_query(icon, &normalized_query.get(), filter.get()));
    let name = icon.name();
    let directional = icon.is_directional();

    view! {
        <Show when={visible}>
            <button
                aria:label={name}
                class="w-[120px] min-h-[96px] flex flex-col items-center justify-center gap-1.5 p-2 rounded-lg border border-border bg-card text-card-foreground hover:bg-muted aria-pressed:border-primary aria-pressed:bg-accent cursor-pointer"
                aria:pressed={is_selected}
                on:click={move || selected.set(SelectedIcon::Builtin(icon))}
            >
                <view class="h-8 flex items-center justify-center bg-transparent">
                    <icon name={name} class={icon_class} />
                </view>
                <text class="w-full text-center text-xs truncate text-muted-foreground">{name}</text>
                <Show when={once(directional)}>
                    <text class="text-[10px] font-medium text-primary">"RTL"</text>
                </Show>
            </button>
        </Show>
    }
}

#[component]
fn IconInspector(
    selected: Signal<SelectedIcon>,
    size: Signal<IconSize>,
    stroke: Signal<StrokePreset>,
    rtl_preview: Signal<bool>,
) -> MountResult<MountPlan> {
    let icon_name = memo(move || selected.get().name().to_owned());
    let meta = memo(move || {
        let item = selected.get();
        let kind = match item {
            SelectedIcon::Builtin(_) if item.is_core() => "Lucide 0.474.0 · shadcn Core",
            SelectedIcon::Builtin(_) => "Lucide 0.474.0",
            SelectedIcon::CustomMark => "Custom IconRegistry SVG",
        };
        let dir = if item.is_directional() {
            "Directional"
        } else {
            "Symmetric"
        };
        let paths = item.path_count();
        let unit = if paths == 1 { "path" } else { "paths" };
        format!("{kind} · {dir} · {paths} {unit}")
    });
    let snippet = memo(move || {
        let item = selected.get();
        let sz = size.get().class();
        let sw = stroke.get().class();
        if item.is_directional() {
            format!(
                "<icon name=\"{}\" class=\"{sz} {sw} rtl:-scale-x-100\" />",
                item.name()
            )
        } else {
            format!("<icon name=\"{}\" class=\"{sz} {sw}\" />", item.name())
        }
    });
    let hero_class = memo(move || {
        hero_icon_sheet(
            stroke.get(),
            selected.get().is_directional(),
            rtl_preview.get(),
        )
    });
    let button_icon_class = memo(move || {
        if !selected.get().is_directional() {
            SheetRef::EMPTY
        } else if rtl_preview.get() {
            SheetRef::new(recipe!("-scale-x-100"))
        } else {
            SheetRef::new(recipe!("rtl:-scale-x-100"))
        }
    });
    let scale_16_class = memo(move || {
        inspector_preview_icon_sheet(
            IconSize::Px16,
            StrokePreset::Regular,
            selected.get().is_directional(),
            rtl_preview.get(),
        )
    });
    let scale_20_class = memo(move || {
        inspector_preview_icon_sheet(
            IconSize::Px20,
            StrokePreset::Regular,
            selected.get().is_directional(),
            rtl_preview.get(),
        )
    });
    let scale_24_class = memo(move || {
        inspector_preview_icon_sheet(
            IconSize::Px24,
            StrokePreset::Regular,
            selected.get().is_directional(),
            rtl_preview.get(),
        )
    });
    let scale_32_class = memo(move || {
        inspector_preview_icon_sheet(
            IconSize::Px32,
            StrokePreset::Regular,
            selected.get().is_directional(),
            rtl_preview.get(),
        )
    });
    let stroke_thin_class = memo(move || {
        inspector_preview_icon_sheet(
            IconSize::Px24,
            StrokePreset::Thin,
            selected.get().is_directional(),
            rtl_preview.get(),
        )
    });
    let stroke_reg_class = memo(move || {
        inspector_preview_icon_sheet(
            IconSize::Px24,
            StrokePreset::Regular,
            selected.get().is_directional(),
            rtl_preview.get(),
        )
    });
    let stroke_bold_class = memo(move || {
        inspector_preview_icon_sheet(
            IconSize::Px24,
            StrokePreset::Bold,
            selected.get().is_directional(),
            rtl_preview.get(),
        )
    });
    let is_directional = memo(move || selected.get().is_directional());

    view! {
        <view
            aria:label="Icon inspector"
            class="w-[312px] shrink-0 h-full rounded-xl border border-border bg-card text-card-foreground overflow-y-auto"
        >
            <view class="flex flex-col gap-2 p-3 bg-transparent">
                <view class="flex flex-col gap-0.5 bg-transparent">
                    <text class="text-base font-semibold text-foreground">{icon_name}</text>
                    <text class="text-xs text-muted-foreground">{meta}</text>
                </view>

                <view class="h-[56px] shrink-0 flex items-center justify-center rounded-lg border border-border bg-background text-foreground">
                    <icon name={icon_name} class={hero_class} />
                </view>

                <view class="flex flex-col gap-1 bg-transparent">
                    <text class="text-xs font-medium text-muted-foreground">"In shadcn::Button"</text>
                    <view class="flex flex-row flex-wrap items-center gap-2 p-2 rounded-lg border border-border bg-background">
                        <Button size={ButtonSize::Sm}>
                            <icon name={icon_name} data:icon="inline-start" class={button_icon_class} />
                            "Action"
                        </Button>
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>
                            "Next"
                            <icon name={icon_name} data:icon="inline-end" class={button_icon_class} />
                        </Button>
                        <Button
                            variant={ButtonVariant::Secondary}
                            size={ButtonSize::IconSm}
                            aria:label="Selected icon button preview"
                        >
                            <icon name={icon_name} class={button_icon_class} />
                        </Button>
                    </view>
                </view>

                <view class="flex flex-col gap-1 bg-transparent">
                    <text class="text-xs font-medium text-muted-foreground">"Scale ladder"</text>
                    <view class="flex flex-row items-end justify-between px-3 py-1.5 rounded-lg border border-border bg-background text-foreground">
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon name={icon_name} class={scale_16_class} />
                            <text class="text-[10px] text-muted-foreground">"16"</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon name={icon_name} class={scale_20_class} />
                            <text class="text-[10px] text-muted-foreground">"20"</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon name={icon_name} class={scale_24_class} />
                            <text class="text-[10px] text-muted-foreground">"24"</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon name={icon_name} class={scale_32_class} />
                            <text class="text-[10px] text-muted-foreground">"32"</text>
                        </view>
                    </view>
                </view>

                <view class="flex flex-col gap-1 bg-transparent">
                    <text class="text-xs font-medium text-muted-foreground">"Stroke weight"</text>
                    <view class="flex flex-row items-center justify-around px-3 py-1.5 rounded-lg border border-border bg-background text-foreground">
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon name={icon_name} class={stroke_thin_class} />
                            <text class="text-[10px] text-muted-foreground">{StrokePreset::Thin.label()}</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon name={icon_name} class={stroke_reg_class} />
                            <text class="text-[10px] text-muted-foreground">{StrokePreset::Regular.label()}</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon name={icon_name} class={stroke_bold_class} />
                            <text class="text-[10px] text-muted-foreground">{StrokePreset::Bold.label()}</text>
                        </view>
                    </view>
                </view>

                <Show when={is_directional}>
                    <view class="flex flex-col gap-1 bg-transparent">
                        <text class="text-xs font-medium text-muted-foreground">"Directional RTL (rtl:-scale-x-100)"</text>
                        <view class="flex flex-row items-center justify-around px-3 py-1.5 rounded-lg border border-border bg-background text-foreground">
                            <view class="flex flex-col items-center gap-1 bg-transparent">
                                <icon name={icon_name} class="size-6 stroke-2" />
                                <text class="text-[10px] text-muted-foreground">"LTR"</text>
                            </view>
                            <view class="flex flex-col items-center gap-1 bg-transparent">
                                <icon name={icon_name} class="size-6 stroke-2 -scale-x-100" />
                                <text class="text-[10px] text-primary">"RTL"</text>
                            </view>
                        </view>
                    </view>
                </Show>

                <view class="flex flex-col gap-1 bg-transparent">
                    <text class="text-xs font-medium text-muted-foreground">"Usage"</text>
                    <view dir="ltr" class="p-2 rounded-lg border border-border bg-background">
                        <text class="text-xs font-mono text-foreground wrap-break-word">{snippet}</text>
                    </view>
                </view>
            </view>
        </view>
    }
}
