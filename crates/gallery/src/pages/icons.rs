//! Lucide 图标可见交互页：基于 `zenui-icons-lucide-catalog`（1,594 规范图标）与编译期
//! `icon_svg!` 自定义图标，支持实时搜索、分类筛选、尺寸/描边/RTL 实时切换与右侧检查器。

use zenui::model::{FieldId, FilterId, FilterSpec, Row, SchemaBuilder, StoreError};
use zenui::prelude::*;
use zenui::shadcn::{Button, ButtonSize, ButtonVariant};
use zenui_icons_lucide_catalog::{ALL, ALL_CANONICAL, LucideCatalogEntry, entry_by_name};

use crate::{CUSTOM_MARK_GLYPH, CUSTOM_MARK_ICON, CUSTOM_MARK_PATHS};

/// 网格单次挂载卡片上限：搜索或筛选命中超限时保持轻快布局，并在摘要中精确展示“已显示 / 总匹配”。
const MAX_VISIBLE_CARDS: usize = 120;

/// 图标目录 `RowStore`（必须在挂载期之外初始化并填充，遵循 ZenUI `model_write_gate` 约束）。
#[derive(Clone)]
pub(crate) struct IconCatalogStore(RowStore<CatalogRow>);

/// 创建并预填默认 93 个精选 Lucide 图标的目录 `RowStore`（须在组件挂载期之外调用）。
pub(crate) fn new_icon_catalog_store() -> IconCatalogStore {
    let schema = SchemaBuilder::new()
        .filter(AllCatalogFilter)
        .build()
        .expect("icon catalog schema");
    let store = RowStore::new(schema);
    sync_catalog_store(&store, "", IconFilter::All);
    IconCatalogStore(store)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CatalogRow {
    entry: &'static LucideCatalogEntry,
}

impl Row for CatalogRow {
    type Key = &'static str;

    fn key(&self) -> Self::Key {
        self.entry.name
    }
}

const ALL_CATALOG_FILTER_ID: FilterId = FilterId::new(0);

#[derive(Clone, Copy)]
struct AllCatalogFilter;

impl FilterSpec<CatalogRow> for AllCatalogFilter {
    fn id(&self) -> FilterId {
        ALL_CATALOG_FILTER_ID
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _: &CatalogRow) -> bool {
        true
    }
}

fn select_visible_entries(
    needle_lower: &str,
    filter: IconFilter,
) -> (Vec<&'static LucideCatalogEntry>, usize, bool) {
    if needle_lower.is_empty() && filter == IconFilter::All {
        let featured: Vec<&'static LucideCatalogEntry> = FEATURED_ICON_NAMES
            .iter()
            .filter_map(|&name| entry_by_name(name))
            .collect();
        return (featured, ALL_CANONICAL.len(), true);
    }
    let source = if needle_lower.is_empty() {
        ALL_CANONICAL
    } else {
        // 非空搜索覆盖全部 1,594 规范名 + 209 官方别名（如 `loader-2`、`home`）。
        ALL
    };
    let mut visible = Vec::with_capacity(MAX_VISIBLE_CARDS);
    let mut total_matched = 0usize;
    for entry in source {
        if matches_normalized_query(entry, needle_lower, filter) {
            total_matched += 1;
            if visible.len() < MAX_VISIBLE_CARDS {
                visible.push(entry);
            }
        }
    }
    (visible, total_matched, false)
}

fn sync_catalog_store(store: &RowStore<CatalogRow>, raw_query: &str, filter: IconFilter) {
    let needle = raw_query.trim().to_ascii_lowercase();
    let (desired, _, _) = select_visible_entries(&needle, filter);
    let existing_ids = store
        .rows(AllCatalogFilter)
        .and_then(|rows| rows.ids())
        .unwrap_or_default();
    let _ = store.transaction(|txn| {
        for id in existing_ids {
            txn.remove(id)?;
        }
        for entry in desired {
            txn.insert(CatalogRow { entry })?;
        }
        Ok::<(), StoreError>(())
    });
}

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
    "loader-circle",
    "minus",
    "ellipsis",
    "octagon-x",
    "panel-left",
    "search",
    "triangle-alert",
    "x",
];

/// 初始网格默认展示的精选 Lucide 图标子集（覆盖全部 17 个 shadcn 核心图标、常用方向性图标与高频 UI 图标）。
const FEATURED_ICON_NAMES: &[&str] = &[
    "activity",
    "app-window",
    "archive",
    "arrow-down",
    "arrow-left",
    "arrow-left-right",
    "arrow-right",
    "arrow-up",
    "arrow-up-right",
    "bell",
    "bold",
    "book-open",
    "calendar",
    "camera",
    "car",
    "chart-bar",
    "chart-line",
    "chart-pie",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "chevrons-left",
    "chevrons-right",
    "chevrons-up-down",
    "circle-alert",
    "circle-arrow-left",
    "circle-arrow-right",
    "circle-check",
    "clipboard-paste",
    "clock",
    "cloud",
    "cloud-upload",
    "code",
    "container",
    "copy",
    "credit-card",
    "download",
    "ellipsis",
    "external-link",
    "eye",
    "eye-off",
    "file",
    "file-text",
    "folder",
    "gauge",
    "globe",
    "grip-vertical",
    "heart",
    "house",
    "image",
    "info",
    "italic",
    "key-round",
    "layout-dashboard",
    "link",
    "loader",
    "loader-circle",
    "lock",
    "log-in",
    "log-out",
    "mail",
    "menu",
    "message-square",
    "minus",
    "moon",
    "octagon-x",
    "palette",
    "panel-left",
    "panel-right",
    "panels-top-left",
    "pencil",
    "plus",
    "refresh-cw",
    "repeat",
    "search",
    "send",
    "settings",
    "share",
    "shield",
    "sliders-horizontal",
    "star",
    "sun",
    "target",
    "terminal",
    "trash",
    "triangle-alert",
    "underline",
    "upload",
    "user",
    "x",
    "zap",
];

fn is_shadcn_core(entry: &LucideCatalogEntry) -> bool {
    SHADCN_CORE_ICONS.contains(&entry.canonical_name)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum IconFilter {
    #[default]
    All,
    ShadcnCore,
    Directional,
}

impl IconFilter {
    fn matches(self, entry: &LucideCatalogEntry) -> bool {
        match self {
            Self::All => true,
            Self::ShadcnCore => is_shadcn_core(entry),
            Self::Directional => entry.directional,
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
    Catalog(&'static LucideCatalogEntry),
    CustomMark,
}

impl std::hash::Hash for SelectedIcon {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Self::Catalog(entry) => {
                0u8.hash(state);
                entry.name.hash(state);
            }
            Self::CustomMark => 1u8.hash(state),
        }
    }
}

impl SelectedIcon {
    const fn name(self) -> &'static str {
        match self {
            Self::Catalog(entry) => entry.name,
            Self::CustomMark => CUSTOM_MARK_ICON,
        }
    }

    const fn const_ident(self) -> Option<&'static str> {
        match self {
            Self::Catalog(entry) => Some(entry.const_ident),
            Self::CustomMark => None,
        }
    }

    const fn glyph(self) -> IconGlyph {
        match self {
            Self::Catalog(entry) => entry.glyph,
            Self::CustomMark => CUSTOM_MARK_GLYPH,
        }
    }

    const fn is_directional(self) -> bool {
        match self {
            Self::Catalog(entry) => entry.directional,
            Self::CustomMark => false,
        }
    }

    fn is_core(self) -> bool {
        match self {
            Self::Catalog(entry) => is_shadcn_core(entry),
            Self::CustomMark => false,
        }
    }

    fn bytecode_len(self) -> usize {
        self.glyph().bytecode().len()
    }
}

fn matches_normalized_query(
    entry: &LucideCatalogEntry,
    needle_lower: &str,
    filter: IconFilter,
) -> bool {
    if !filter.matches(entry) {
        return false;
    }
    if needle_lower.is_empty() {
        return true;
    }
    entry.name.contains(needle_lower)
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

fn forced_mirror_icon_sheet(size: IconSize, stroke: StrokePreset) -> SheetRef {
    SheetRef::new(match (size, stroke) {
        (IconSize::Px16, StrokePreset::Thin) => recipe!("size-4 stroke-[1.5] -scale-x-100"),
        (IconSize::Px16, StrokePreset::Regular) => recipe!("size-4 stroke-2 -scale-x-100"),
        (IconSize::Px16, StrokePreset::Bold) => recipe!("size-4 stroke-[2.5] -scale-x-100"),
        (IconSize::Px20, StrokePreset::Thin) => recipe!("size-5 stroke-[1.5] -scale-x-100"),
        (IconSize::Px20, StrokePreset::Regular) => recipe!("size-5 stroke-2 -scale-x-100"),
        (IconSize::Px20, StrokePreset::Bold) => recipe!("size-5 stroke-[2.5] -scale-x-100"),
        (IconSize::Px24, StrokePreset::Thin) => recipe!("size-6 stroke-[1.5] -scale-x-100"),
        (IconSize::Px24, StrokePreset::Regular) => recipe!("size-6 stroke-2 -scale-x-100"),
        (IconSize::Px24, StrokePreset::Bold) => recipe!("size-6 stroke-[2.5] -scale-x-100"),
        (IconSize::Px32, StrokePreset::Thin) => recipe!("size-8 stroke-[1.5] -scale-x-100"),
        (IconSize::Px32, StrokePreset::Regular) => recipe!("size-8 stroke-2 -scale-x-100"),
        (IconSize::Px32, StrokePreset::Bold) => recipe!("size-8 stroke-[2.5] -scale-x-100"),
    })
}

fn directional_icon_sheet(size: IconSize, stroke: StrokePreset, rtl_preview: bool) -> SheetRef {
    if rtl_preview {
        forced_mirror_icon_sheet(size, stroke)
    } else {
        // 方向性图标由 IconFlags::RTL_MIRROR 在 `:dir(rtl)` 自动镜像，无需附加 CSS 变换。
        symmetric_icon_sheet(size, stroke)
    }
}

fn hero_icon_sheet(stroke: StrokePreset, directional: bool, rtl_preview: bool) -> SheetRef {
    SheetRef::new(match (stroke, directional && rtl_preview) {
        (StrokePreset::Thin, false) => recipe!("size-12 stroke-[1.5]"),
        (StrokePreset::Regular, false) => recipe!("size-12 stroke-2"),
        (StrokePreset::Bold, false) => recipe!("size-12 stroke-[2.5]"),
        (StrokePreset::Thin, true) => recipe!("size-12 stroke-[1.5] -scale-x-100"),
        (StrokePreset::Regular, true) => recipe!("size-12 stroke-2 -scale-x-100"),
        (StrokePreset::Bold, true) => recipe!("size-12 stroke-[2.5] -scale-x-100"),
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
pub(crate) fn IconsPage(
    store: IconCatalogStore,
    query: Signal<String>,
    filter: Signal<IconFilter>,
) -> MountResult<MountPlan> {
    let size = signal(IconSize::Px24);
    let stroke = signal(StrokePreset::Regular);
    let rtl_preview = signal(false);
    let initial_selected = entry_by_name("chevron-right")
        .map(SelectedIcon::Catalog)
        .unwrap_or(SelectedIcon::CustomMark);
    let selected = signal(initial_selected);

    let alias_count = ALL.len().saturating_sub(ALL_CANONICAL.len());
    let all_label = format!("All ({})", ALL_CANONICAL.len());
    let core_label = format!("shadcn Core ({})", SHADCN_CORE_ICONS.len());
    let directional_count = ALL_CANONICAL
        .iter()
        .filter(|entry| entry.directional)
        .count();
    let directional_label = format!("Directional ({directional_count})");

    let catalog_store = store.0;

    let has_query = memo(move || !query.get().is_empty());
    let summary = memo(move || {
        let needle = query.get().trim().to_ascii_lowercase();
        let f = filter.get();
        let (visible, total_matched, is_featured_default) = select_visible_entries(&needle, f);
        if is_featured_default {
            format!(
                "Showing {} featured of {} Lucide icons (+ {alias_count} aliases searchable) + 1 icon_svg! custom mark",
                visible.len(),
                total_matched
            )
        } else if visible.len() == total_matched {
            format!(
                "Showing {} of {} matching Lucide icons + 1 icon_svg! custom mark",
                visible.len(),
                total_matched
            )
        } else {
            format!(
                "Showing first {} of {} matching Lucide icons + 1 icon_svg! custom mark",
                visible.len(),
                total_matched
            )
        }
    });

    let store_input = catalog_store.clone();
    let clear_search_node = zenui::view::ChildrenFactory::from({
        let store_clear = catalog_store.clone();
        move || {
            let store_show = store_clear.clone();
            Ok(MountPlan::new(vec![zenui::view::show(
                has_query,
                move || {
                    let store = store_show.clone();
                    view! {
                        <Button
                            aria:label="Clear search"
                            variant={ButtonVariant::Ghost}
                            size={ButtonSize::IconXs}
                            on:click={move || {
                                sync_catalog_store(&store, "", filter.get());
                                query.set(String::new());
                            }}
                        >
                            <icon glyph={zenui::icons::X} />
                        </Button>
                    }
                },
                None,
            )]))
        }
    });
    let store_all = catalog_store.clone();
    let store_core = catalog_store.clone();
    let store_dir = catalog_store.clone();

    view! {
        <view class="w-full h-full flex flex-col gap-4 min-h-0 bg-transparent">
            <view class="flex flex-col gap-3 shrink-0 p-4 rounded-xl border border-border bg-card text-card-foreground">
                <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                    <view class="flex flex-row items-center gap-2 flex-1 min-w-[240px] px-3 h-9 rounded-lg border border-input bg-background focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50">
                        <icon glyph={zenui::icons::SEARCH} class="size-4 stroke-2 text-muted-foreground" />
                        <text-input
                            aria:label="Filter icons"
                            placeholder="Filter icons by kebab-case name (e.g. chevron, loader-2, a-arrow-down)..."
                            class="border-0 p-0 bg-transparent outline-none text-sm text-foreground placeholder:text-muted-foreground"
                            value={query}
                            on:input={move |event: &mut InputEvent| {
                                let next = event.value().to_owned();
                                sync_catalog_store(&store_input, &next, filter.get());
                                query.set(next);
                            }}
                        />
                        {clear_search_node}
                    </view>

                    <view class="flex flex-row items-center gap-1.5 bg-transparent">
                        <Button
                            aria:label="Filter all icons"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            class={pressed_pill_sheet()}
                            aria:pressed={memo(move || filter.get() == IconFilter::All)}
                            on:click={move || {
                                sync_catalog_store(&store_all, &query.get(), IconFilter::All);
                                filter.set(IconFilter::All);
                            }}
                        >
                            <text>{once(all_label)}</text>
                        </Button>
                        <Button
                            aria:label="Filter shadcn core icons"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            class={pressed_pill_sheet()}
                            aria:pressed={memo(move || filter.get() == IconFilter::ShadcnCore)}
                            on:click={move || {
                                sync_catalog_store(&store_core, &query.get(), IconFilter::ShadcnCore);
                                filter.set(IconFilter::ShadcnCore);
                            }}
                        >
                            <text>{once(core_label)}</text>
                        </Button>
                        <Button
                            aria:label="Filter directional icons"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            class={pressed_pill_sheet()}
                            aria:pressed={memo(move || filter.get() == IconFilter::Directional)}
                            on:click={move || {
                                sync_catalog_store(&store_dir, &query.get(), IconFilter::Directional);
                                filter.set(IconFilter::Directional);
                            }}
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
                            <icon glyph={zenui::icons::ARROW_LEFT_RIGHT} data:icon="inline-start" />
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
                                store={catalog_store}
                                size={size}
                                stroke={stroke}
                                rtl_preview={rtl_preview}
                                selected={selected}
                            />
                        </view>

                        <view class="flex flex-col gap-2.5 pt-3 border-t border-border bg-transparent">
                            <text class="text-xs font-semibold text-muted-foreground">"Compile-Time icon_svg! + Stroked Dot / Stroke-0 Check"</text>
                            <view class="flex flex-row flex-wrap items-center gap-3 bg-transparent">
                                <button
                                    aria:label="Select custom app-mark icon"
                                    class="w-[152px] min-h-[88px] flex flex-col items-center justify-center gap-2 p-2 rounded-lg border border-border bg-card text-card-foreground hover:bg-muted aria-pressed:border-primary aria-pressed:bg-accent cursor-pointer"
                                    aria:pressed={memo(move || selected.get() == SelectedIcon::CustomMark)}
                                    on:click={move || selected.set(SelectedIcon::CustomMark)}
                                >
                                    <icon
                                        glyph={CUSTOM_MARK_GLYPH}
                                        class={memo(move || symmetric_icon_sheet(size.get(), stroke.get()))}
                                    />
                                    <text class="text-xs font-mono text-muted-foreground">"app-mark (icon_svg!)"</text>
                                </button>

                                <view class="flex flex-row items-center gap-4 px-4 py-2 min-h-[88px] rounded-lg border border-border bg-card">
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon glyph={zenui::icons::INFO} class="size-6 stroke-2 text-info" />
                                        <text class="text-xs text-muted-foreground">"info dot"</text>
                                    </view>
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon glyph={zenui::icons::TRIANGLE_ALERT} class="size-6 stroke-2 text-warning" />
                                        <text class="text-xs text-muted-foreground">"alert dot"</text>
                                    </view>
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon glyph={zenui::icons::CIRCLE_CHECK} class="size-6 stroke-2 text-success" />
                                        <text class="text-xs text-muted-foreground">"success"</text>
                                    </view>
                                    <view class="flex flex-col items-center gap-1.5 bg-transparent">
                                        <icon glyph={zenui::icons::CHECK} class="size-6 stroke-0 text-foreground" />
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
    store: RowStore<CatalogRow>,
    size: Signal<IconSize>,
    stroke: Signal<StrokePreset>,
    rtl_preview: Signal<bool>,
    selected: Signal<SelectedIcon>,
) -> MountResult<MountPlan> {
    let symmetric_icon_class = memo(move || symmetric_icon_sheet(size.get(), stroke.get()));
    let directional_icon_class =
        memo(move || directional_icon_sheet(size.get(), stroke.get(), rtl_preview.get()));
    let selected_memo = memo(move || Some(selected.get()));
    let selected_selector = zenui::key_selector(selected_memo);
    let rows = store.rows(AllCatalogFilter).expect("catalog rows");

    view! {
        <For each={rows} key={|row: &CatalogRow| row.entry.name}>
            {move |row: RowView<CatalogRow>| {
                let entry = row.get().entry;
                let icon_class = if entry.directional {
                    directional_icon_class
                } else {
                    symmetric_icon_class
                };
                let is_selected = selected_selector.watch(SelectedIcon::Catalog(entry));
                icon_card(entry, icon_class, is_selected, selected)
            }}
        </For>
    }
}

fn icon_card(
    entry: &'static LucideCatalogEntry,
    icon_class: Memo<SheetRef>,
    is_selected: Signal<bool>,
    selected: Signal<SelectedIcon>,
) -> MountResult<MountPlan> {
    let name = entry.name;
    let directional = entry.directional;
    let glyph = entry.glyph;

    view! {
        <button
            aria:label={name}
            class="w-[120px] min-h-[96px] flex flex-col items-center justify-center gap-1.5 p-2 rounded-lg border border-border bg-card text-card-foreground hover:bg-muted aria-pressed:border-primary aria-pressed:bg-accent cursor-pointer"
            aria:pressed={is_selected}
            on:click={move || selected.set(SelectedIcon::Catalog(entry))}
        >
            <view class="h-8 flex items-center justify-center bg-transparent">
                <icon glyph={glyph} class={icon_class} />
            </view>
            <text class="w-full text-center text-xs truncate text-muted-foreground">{name}</text>
            <Show when={once(directional)}>
                <text class="text-[10px] font-medium text-primary">"RTL"</text>
            </Show>
        </button>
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
    let icon_glyph = memo(move || selected.get().glyph());
    let meta = memo(move || {
        let item = selected.get();
        let kind = match item {
            SelectedIcon::Catalog(_) if item.is_core() => "Lucide 0.511.0 · shadcn Core",
            SelectedIcon::Catalog(_) => "Lucide 0.511.0",
            SelectedIcon::CustomMark => "Compile-time icon_svg!",
        };
        let dir = if item.is_directional() {
            "Directional (auto-RTL)"
        } else {
            "Symmetric"
        };
        let bytes = item.bytecode_len();
        let extra = match item {
            SelectedIcon::CustomMark => format!("{} paths · {bytes} B", CUSTOM_MARK_PATHS.len()),
            SelectedIcon::Catalog(_) => format!("{bytes} B Q8.8"),
        };
        format!("{kind} · {dir} · {extra}")
    });
    let snippet = memo(move || {
        let item = selected.get();
        let sz = size.get().class();
        let sw = stroke.get().class();
        match item.const_ident() {
            Some(ident) => format!("<icon glyph={{zenui::icons::{ident}}} class=\"{sz} {sw}\" />"),
            None => format!("<icon glyph={{CUSTOM_MARK_GLYPH}} class=\"{sz} {sw}\" />"),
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
        if selected.get().is_directional() && rtl_preview.get() {
            SheetRef::new(recipe!("-scale-x-100"))
        } else {
            SheetRef::EMPTY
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

                <view class="min-h-14 shrink-0 flex items-center justify-center rounded-lg border border-border bg-background text-foreground">
                    <icon glyph={icon_glyph} class={hero_class} />
                </view>

                <view class="flex flex-col gap-1 bg-transparent">
                    <text class="text-xs font-medium text-muted-foreground">"In shadcn::Button"</text>
                    <view class="flex flex-row flex-wrap items-center gap-2 p-2 rounded-lg border border-border bg-background">
                        <Button size={ButtonSize::Sm}>
                            <icon glyph={icon_glyph} data:icon="inline-start" class={button_icon_class} />
                            "Action"
                        </Button>
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>
                            "Next"
                            <icon glyph={icon_glyph} data:icon="inline-end" class={button_icon_class} />
                        </Button>
                        <Button
                            variant={ButtonVariant::Secondary}
                            size={ButtonSize::IconSm}
                            aria:label="Selected icon button preview"
                        >
                            <icon glyph={icon_glyph} class={button_icon_class} />
                        </Button>
                    </view>
                </view>

                <view class="flex flex-col gap-1 bg-transparent">
                    <text class="text-xs font-medium text-muted-foreground">"Scale ladder"</text>
                    <view class="flex flex-row items-end justify-between px-3 py-1.5 rounded-lg border border-border bg-background text-foreground">
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon glyph={icon_glyph} class={scale_16_class} />
                            <text class="text-[10px] text-muted-foreground">"16"</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon glyph={icon_glyph} class={scale_20_class} />
                            <text class="text-[10px] text-muted-foreground">"20"</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon glyph={icon_glyph} class={scale_24_class} />
                            <text class="text-[10px] text-muted-foreground">"24"</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon glyph={icon_glyph} class={scale_32_class} />
                            <text class="text-[10px] text-muted-foreground">"32"</text>
                        </view>
                    </view>
                </view>

                <view class="flex flex-col gap-1 bg-transparent">
                    <text class="text-xs font-medium text-muted-foreground">"Stroke weight"</text>
                    <view class="flex flex-row items-center justify-around px-3 py-1.5 rounded-lg border border-border bg-background text-foreground">
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon glyph={icon_glyph} class={stroke_thin_class} />
                            <text class="text-[10px] text-muted-foreground">{StrokePreset::Thin.label()}</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon glyph={icon_glyph} class={stroke_reg_class} />
                            <text class="text-[10px] text-muted-foreground">{StrokePreset::Regular.label()}</text>
                        </view>
                        <view class="flex flex-col items-center gap-1 bg-transparent">
                            <icon glyph={icon_glyph} class={stroke_bold_class} />
                            <text class="text-[10px] text-muted-foreground">{StrokePreset::Bold.label()}</text>
                        </view>
                    </view>
                </view>

                <Show when={is_directional}>
                    <view class="flex flex-col gap-1 bg-transparent">
                        <text class="text-xs font-medium text-muted-foreground">"Directional RTL (auto-mirror)"</text>
                        <view class="flex flex-row items-center justify-around px-3 py-1.5 rounded-lg border border-border bg-background text-foreground">
                            <view class="flex flex-col items-center gap-1 bg-transparent">
                                <icon glyph={icon_glyph} mirror={false} class="size-6 stroke-2" />
                                <text class="text-[10px] text-muted-foreground">"LTR"</text>
                            </view>
                            <view class="flex flex-col items-center gap-1 bg-transparent">
                                <icon glyph={icon_glyph} mirror={false} class="size-6 stroke-2 -scale-x-100" />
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
