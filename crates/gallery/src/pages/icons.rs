//! Lucide 图标可见交互页：搜索、分类筛选、尺寸/描边/RTL 实时切换与右侧检查器。

use zenui::prelude::*;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

fn matches_query(icon: BuiltinIcon, query: &str, filter: IconFilter) -> bool {
    let needle = query.trim();
    if needle.is_empty() {
        return filter.matches(icon);
    }
    matches_normalized_query(icon, &needle.to_ascii_lowercase(), filter)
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
            <view class="flex flex-col gap-3 shrink-0 p-4 rounded-xl border border-zinc-200 dark:border-zinc-800 bg-zinc-50 dark:bg-zinc-900">
                <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                    <view class="flex flex-row items-center gap-2 flex-1 min-w-[240px] px-3 h-9 rounded-lg border border-zinc-300 dark:border-zinc-700 bg-white dark:bg-zinc-950">
                        <icon name="search" class="size-4 stroke-2 text-zinc-400" />
                        <text-input
                            aria:label="Filter icons"
                            placeholder="Filter icons by kebab-case name (e.g. chevron, loader, alert)..."
                            class="border-0 p-0 bg-transparent text-sm text-zinc-950 dark:text-zinc-50 placeholder:text-zinc-400"
                            value={query}
                            on:input={move |event: &mut InputEvent| query.set(event.value().to_owned())}
                        />
                        <Show when={has_query}>
                            <button
                                aria:label="Clear search"
                                class="border-0 p-1 min-h-0 rounded-sm bg-transparent text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800 cursor-pointer"
                                on:click={move || query.set(String::new())}
                            >
                                <icon name="x" class="size-4 stroke-2" />
                            </button>
                        </Show>
                    </view>

                    <view class="flex flex-row items-center gap-1.5 bg-transparent">
                        <button
                            aria:label="Filter all icons"
                            class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                            aria:pressed={memo(move || filter.get() == IconFilter::All)}
                            on:click={move || filter.set(IconFilter::All)}
                        ><text>{once(all_label)}</text></button>
                        <button
                            aria:label="Filter shadcn core icons"
                            class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                            aria:pressed={memo(move || filter.get() == IconFilter::ShadcnCore)}
                            on:click={move || filter.set(IconFilter::ShadcnCore)}
                        ><text>{once(core_label)}</text></button>
                        <button
                            aria:label="Filter directional icons"
                            class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                            aria:pressed={memo(move || filter.get() == IconFilter::Directional)}
                            on:click={move || filter.set(IconFilter::Directional)}
                        ><text>{once(directional_label)}</text></button>
                    </view>
                </view>

                <view class="flex flex-row flex-wrap items-center justify-between gap-3 bg-transparent">
                    <view class="flex flex-row flex-wrap items-center gap-4 bg-transparent">
                        <view class="flex flex-row items-center gap-1.5 bg-transparent">
                            <text class="text-xs font-medium text-zinc-500 dark:text-zinc-400">"Size"</text>
                            <button
                                aria:label="Size 16px"
                                class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                                aria:pressed={memo(move || size.get() == IconSize::Px16)}
                                on:click={move || size.set(IconSize::Px16)}
                            >"16"</button>
                            <button
                                aria:label="Size 20px"
                                class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                                aria:pressed={memo(move || size.get() == IconSize::Px20)}
                                on:click={move || size.set(IconSize::Px20)}
                            >"20"</button>
                            <button
                                aria:label="Size 24px"
                                class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                                aria:pressed={memo(move || size.get() == IconSize::Px24)}
                                on:click={move || size.set(IconSize::Px24)}
                            >"24"</button>
                            <button
                                aria:label="Size 32px"
                                class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                                aria:pressed={memo(move || size.get() == IconSize::Px32)}
                                on:click={move || size.set(IconSize::Px32)}
                            >"32"</button>
                        </view>

                        <view class="flex flex-row items-center gap-1.5 bg-transparent">
                            <text class="text-xs font-medium text-zinc-500 dark:text-zinc-400">"Stroke"</text>
                            <button
                                aria:label="Stroke 1.5"
                                class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                                aria:pressed={memo(move || stroke.get() == StrokePreset::Thin)}
                                on:click={move || stroke.set(StrokePreset::Thin)}
                            >"1.5"</button>
                            <button
                                aria:label="Stroke 2.0"
                                class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                                aria:pressed={memo(move || stroke.get() == StrokePreset::Regular)}
                                on:click={move || stroke.set(StrokePreset::Regular)}
                            >"2.0"</button>
                            <button
                                aria:label="Stroke 2.5"
                                class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                                aria:pressed={memo(move || stroke.get() == StrokePreset::Bold)}
                                on:click={move || stroke.set(StrokePreset::Bold)}
                            >"2.5"</button>
                        </view>

                        <button
                            aria:label="Toggle RTL mirror preview"
                            class="px-2.5 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-100 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white aria-pressed:border-zinc-900 dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 dark:aria-pressed:border-zinc-100 cursor-pointer"
                            aria:pressed={rtl_preview}
                            on:click={move || rtl_preview.set(!rtl_preview.get())}
                        >
                            <view class="flex flex-row items-center gap-1.5 bg-transparent">
                                <icon name="arrow-left-right" class="size-3.5 stroke-2" />
                                <text>{move || if rtl_preview.get() { "Mirror: Forced".to_owned() } else { "Mirror: Auto (RTL)".to_owned() }}</text>
                            </view>
                        </button>
                    </view>

                    <text class="text-xs text-zinc-500 dark:text-zinc-400">{summary}</text>
                </view>
            </view>

            <view class="flex-1 flex flex-row gap-4 min-h-0 bg-transparent">
                <view class="flex-1 min-w-0 min-h-0 overflow-y-auto pr-2 bg-transparent">
                    <view class="flex flex-col gap-5 pb-4 bg-transparent">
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

                        <view class="flex flex-col gap-2.5 pt-3 border-t border-zinc-200 dark:border-zinc-800 bg-transparent">
                            <text class="text-xs font-semibold text-zinc-500 dark:text-zinc-400">"Custom SVG Registry + Stroked Dot / Stroke-0 Check"</text>
                            <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                                <button
                                    aria:label="Select custom app-mark icon"
                                    class="w-[152px] h-[88px] flex flex-col items-center justify-center gap-2 p-2 rounded-lg border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 hover:bg-zinc-50 dark:hover:bg-zinc-800 aria-pressed:border-zinc-900 dark:aria-pressed:border-zinc-100 aria-pressed:bg-zinc-100 dark:aria-pressed:bg-zinc-800 cursor-pointer"
                                    aria:pressed={memo(move || selected.get() == SelectedIcon::CustomMark)}
                                    on:click={move || selected.set(SelectedIcon::CustomMark)}
                                >
                                    <icon
                                        name={CUSTOM_MARK_ICON}
                                        class={memo(move || format!("{} {} fill-none stroke-current", size.get().class(), stroke.get().class()))}
                                    />
                                    <text class="text-xs font-mono text-zinc-600 dark:text-zinc-400">"app-mark (SVG)"</text>
                                </button>

                                <view class="flex flex-row items-center gap-4 px-4 h-[88px] rounded-lg border border-zinc-200 dark:border-zinc-800 bg-zinc-50 dark:bg-zinc-900">
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon name="info" class="size-6 stroke-2 fill-none stroke-current text-blue-600 dark:text-blue-400" />
                                        <text class="text-xs text-zinc-500 dark:text-zinc-400">"info dot"</text>
                                    </view>
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon name="triangle-alert" class="size-6 stroke-2 fill-none stroke-current text-amber-600 dark:text-amber-400" />
                                        <text class="text-xs text-zinc-500 dark:text-zinc-400">"alert dot"</text>
                                    </view>
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon name="circle-check" class="size-6 stroke-2 fill-none stroke-current text-emerald-600 dark:text-emerald-400" />
                                        <text class="text-xs text-zinc-500 dark:text-zinc-400">"emerald"</text>
                                    </view>
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon name="check" class="size-6 stroke-0 text-zinc-900 dark:text-zinc-100" />
                                        <text class="text-xs text-zinc-500 dark:text-zinc-400">"stroke-0"</text>
                                    </view>
                                </view>
                            </view>
                        </view>
                    </view>
                </view>

                <IconInspector selected={selected} size={size} stroke={stroke} />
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
    let mut nodes = Vec::with_capacity(BuiltinIcon::ALL.len());
    for &icon in BuiltinIcon::ALL {
        nodes.push(component("IconCard", move || {
            icon_card(icon, query, filter, size, stroke, rtl_preview, selected)
        }));
    }
    Ok(MountPlan::new(nodes))
}

fn icon_card(
    icon: BuiltinIcon,
    query: Signal<String>,
    filter: Signal<IconFilter>,
    size: Signal<IconSize>,
    stroke: Signal<StrokePreset>,
    rtl_preview: Signal<bool>,
    selected: Signal<SelectedIcon>,
) -> MountResult<MountPlan> {
    let visible = memo(move || matches_query(icon, &query.get(), filter.get()));
    let is_selected = memo(move || selected.get() == SelectedIcon::Builtin(icon));
    let icon_class = memo(move || {
        let mut cls = format!(
            "{} {} fill-none stroke-current",
            size.get().class(),
            stroke.get().class()
        );
        if icon.is_directional() {
            if rtl_preview.get() {
                cls.push_str(" -scale-x-100");
            } else {
                cls.push_str(" rtl:-scale-x-100");
            }
        }
        cls
    });
    let name = icon.name();
    let directional = icon.is_directional();

    view! {
        <Show when={visible}>
            <button
                aria:label={name}
                class="w-[120px] h-[96px] flex flex-col items-center justify-center gap-1.5 p-2 rounded-lg border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-zinc-900 dark:text-zinc-100 hover:bg-zinc-50 dark:hover:bg-zinc-800 hover:border-zinc-300 dark:hover:border-zinc-700 aria-pressed:border-zinc-900 dark:aria-pressed:border-zinc-100 aria-pressed:bg-zinc-100 dark:aria-pressed:bg-zinc-800 cursor-pointer"
                aria:pressed={is_selected}
                on:click={move || selected.set(SelectedIcon::Builtin(icon))}
            >
                <view class="h-8 flex items-center justify-center bg-transparent">
                    <icon name={name} class={icon_class} />
                </view>
                <text class="w-full text-center text-xs truncate text-zinc-600 dark:text-zinc-400">{name}</text>
                <Show when={once(directional)}>
                    <text class="text-[10px] font-medium text-blue-600 dark:text-blue-400">"RTL"</text>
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
    let hero_class =
        memo(move || format!("size-12 {} fill-none stroke-current", stroke.get().class()));
    let is_directional = memo(move || selected.get().is_directional());

    view! {
        <view
            aria:label="Icon inspector"
            class="w-[300px] shrink-0 flex flex-col gap-3 p-4 rounded-xl border border-zinc-200 dark:border-zinc-800 bg-zinc-50 dark:bg-zinc-900 overflow-y-auto"
        >
            <view class="flex flex-col gap-0.5 bg-transparent">
                <text class="text-base font-semibold text-zinc-950 dark:text-zinc-50">{icon_name}</text>
                <text class="text-xs text-zinc-500 dark:text-zinc-400">{meta}</text>
            </view>

            <view class="h-[88px] shrink-0 flex items-center justify-center rounded-lg border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-950 text-zinc-950 dark:text-zinc-50">
                <icon name={icon_name} class={hero_class} />
            </view>

            <view class="flex flex-col gap-1.5 bg-transparent">
                <text class="text-xs font-medium text-zinc-500 dark:text-zinc-400">"Scale ladder"</text>
                <view class="flex flex-row items-end justify-between px-3 py-2.5 rounded-lg border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-950 text-zinc-900 dark:text-zinc-100">
                    <view class="flex flex-col items-center gap-1 bg-transparent">
                        <icon name={icon_name} class="size-4 stroke-2" />
                        <text class="text-[10px] text-zinc-500">"16"</text>
                    </view>
                    <view class="flex flex-col items-center gap-1 bg-transparent">
                        <icon name={icon_name} class="size-5 stroke-2" />
                        <text class="text-[10px] text-zinc-500">"20"</text>
                    </view>
                    <view class="flex flex-col items-center gap-1 bg-transparent">
                        <icon name={icon_name} class="size-6 stroke-2" />
                        <text class="text-[10px] text-zinc-500">"24"</text>
                    </view>
                    <view class="flex flex-col items-center gap-1 bg-transparent">
                        <icon name={icon_name} class="size-8 stroke-2" />
                        <text class="text-[10px] text-zinc-500">"32"</text>
                    </view>
                </view>
            </view>

            <view class="flex flex-col gap-1.5 bg-transparent">
                <text class="text-xs font-medium text-zinc-500 dark:text-zinc-400">"Stroke weight"</text>
                <view class="flex flex-row items-center justify-around px-3 py-2.5 rounded-lg border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-950 text-zinc-900 dark:text-zinc-100">
                    <view class="flex flex-col items-center gap-1 bg-transparent">
                        <icon name={icon_name} class="size-6 stroke-[1.5]" />
                        <text class="text-[10px] text-zinc-500">{StrokePreset::Thin.label()}</text>
                    </view>
                    <view class="flex flex-col items-center gap-1 bg-transparent">
                        <icon name={icon_name} class="size-6 stroke-2" />
                        <text class="text-[10px] text-zinc-500">{StrokePreset::Regular.label()}</text>
                    </view>
                    <view class="flex flex-col items-center gap-1 bg-transparent">
                        <icon name={icon_name} class="size-6 stroke-[2.5]" />
                        <text class="text-[10px] text-zinc-500">{StrokePreset::Bold.label()}</text>
                    </view>
                </view>
            </view>

            <Show when={is_directional}>
                <view class="flex flex-col gap-1.5 bg-transparent">
                    <text class="text-xs font-medium text-zinc-500 dark:text-zinc-400">"Directional RTL (rtl:-scale-x-100)"</text>
                    <view class="flex flex-row items-center justify-around px-3 py-2.5 rounded-lg border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-950 text-zinc-900 dark:text-zinc-100">
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon name={icon_name} class="size-6 stroke-2" />
                            <text class="text-[10px] text-zinc-500">"LTR"</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon name={icon_name} class="size-6 stroke-2 -scale-x-100" />
                            <text class="text-[10px] text-blue-600 dark:text-blue-400">"RTL"</text>
                        </view>
                    </view>
                </view>
            </Show>

            <view class="flex flex-col gap-1.5 bg-transparent">
                <text class="text-xs font-medium text-zinc-500 dark:text-zinc-400">"Usage"</text>
                <view class="p-2.5 rounded-lg border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-950">
                    <text class="text-xs font-mono text-zinc-800 dark:text-zinc-200 break-all">{snippet}</text>
                </view>
            </view>
        </view>
    }
}
