//! 可见 gallery 外壳：全语义 shadcn token、分组侧栏导航、顶栏实时全局开关
//! （Light/Dark、LTR/RTL、Text Scale 100%/125%/150%）与当前页面内容区。

use std::time::Duration;

use zenui::prelude::*;
use zenui::shadcn::{Button, ButtonSize, ButtonVariant, Separator};
use zenui::ui::AnnouncerHost;
use zenui::ui::behavior::announce::Announcer;

use crate::pages::{
    AlertPage, AspectRatioPage, AvatarPage, BadgePage, ButtonGroupPage, ButtonPage, CardPage,
    CheckboxPage, EmptyPage, FieldPage, IconsPage, InputGroupPage, InputPage, ItemPage, KbdPage,
    LabelPage, MarkerPage, NativeSelectPage, Page, PageSection, ProgressPage, RadioGroupPage,
    SeparatorPage, SkeletonPage, SliderPage, SpinnerPage, SwitchPage, TextareaPage,
    ToggleGroupPage, TogglePage,
};

/// 可见 gallery 的窗口目录键。
pub const GALLERY_WINDOW: &str = "gallery";

/// 可见 gallery 的启动选项（默认打开 `Page::Icons`、LTR）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GalleryLaunchOptions {
    initial_page: Page,
    initial_rtl: bool,
}

impl GalleryLaunchOptions {
    /// 默认启动选项（`Page::Icons`、LTR）。
    pub const fn new() -> Self {
        Self {
            initial_page: Page::Icons,
            initial_rtl: false,
        }
    }

    /// 指定初始页面。
    #[must_use]
    pub const fn initial_page(mut self, page: Page) -> Self {
        self.initial_page = page;
        self
    }

    /// 指定初始方向是否为 RTL。
    #[must_use]
    pub const fn initial_rtl(mut self, rtl: bool) -> Self {
        self.initial_rtl = rtl;
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TextScale {
    #[default]
    Pct100,
    Pct125,
    Pct150,
}

impl TextScale {
    const fn next(self) -> Self {
        match self {
            Self::Pct100 => Self::Pct125,
            Self::Pct125 => Self::Pct150,
            Self::Pct150 => Self::Pct100,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Pct100 => "100%",
            Self::Pct125 => "125%",
            Self::Pct150 => "150%",
        }
    }

    const fn root_font_size(self) -> &'static str {
        match self {
            Self::Pct100 => "16px",
            Self::Pct125 => "20px",
            Self::Pct150 => "24px",
        }
    }
}

/// 以默认选项声明并显示 gallery 主窗口。
///
/// # Errors
///
/// 目录声明失败或 primary 窗口无法打开时返回 [`WindowError`]。
pub fn open_gallery_window(runtime: &mut Runtime) -> Result<WindowCtx, WindowError> {
    open_gallery_window_with(runtime, GalleryLaunchOptions::default())
}

/// 按自定义启动选项声明并显示 gallery 主窗口。
///
/// # Errors
///
/// 目录声明失败或 primary 窗口无法打开时返回 [`WindowError`]。
pub fn open_gallery_window_with(
    runtime: &mut Runtime,
    options: GalleryLaunchOptions,
) -> Result<WindowCtx, WindowError> {
    runtime.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new(GALLERY_WINDOW)
                .primary()
                .titled("ZenUI Gallery")
                .sized(1280, 840),
            move |window| {
                view! { <GalleryApp window={window} options={options} /> }
            },
        )?;
        Ok(())
    })?;
    runtime.show(GALLERY_WINDOW)
}

/// 文档站式可见 gallery 外壳：左侧分组导航、顶栏全局开关与页面主体。
#[component]
pub fn GalleryApp(
    window: WindowCtx,
    #[optional] options: GalleryLaunchOptions,
) -> MountResult<MountPlan> {
    let cx = mount_cx()?;
    let announcer = Announcer::with_delay(cx.clock()?, Duration::from_millis(50));

    let page = signal(options.initial_page);
    let rtl = signal(options.initial_rtl);
    let text_scale = signal(TextScale::Pct100);
    let dark = memo(move || {
        window
            .appearance()
            .is_ok_and(|value| value == Appearance::Dark)
    });
    let dir_attr = memo(move || {
        if rtl.get() {
            String::from("rtl")
        } else {
            String::from("ltr")
        }
    });
    let direction = memo(move || {
        if rtl.get() {
            Direction::Rtl
        } else {
            Direction::Ltr
        }
    });
    let root_font_size = memo(move || text_scale.get().root_font_size().to_owned());
    let is_icons = memo(move || page.get() == Page::Icons);
    let is_alert = memo(move || page.get() == Page::Alert);
    let is_aspect_ratio = memo(move || page.get() == Page::AspectRatio);
    let is_avatar = memo(move || page.get() == Page::Avatar);
    let is_badge = memo(move || page.get() == Page::Badge);
    let is_button = memo(move || page.get() == Page::Button);
    let is_button_group = memo(move || page.get() == Page::ButtonGroup);
    let is_card = memo(move || page.get() == Page::Card);
    let is_checkbox = memo(move || page.get() == Page::Checkbox);
    let is_empty = memo(move || page.get() == Page::Empty);
    let is_field = memo(move || page.get() == Page::Field);
    let is_input = memo(move || page.get() == Page::Input);
    let is_input_group = memo(move || page.get() == Page::InputGroup);
    let is_item = memo(move || page.get() == Page::Item);
    let is_kbd = memo(move || page.get() == Page::Kbd);
    let is_label = memo(move || page.get() == Page::Label);
    let is_marker = memo(move || page.get() == Page::Marker);
    let is_native_select = memo(move || page.get() == Page::NativeSelect);
    let is_progress = memo(move || page.get() == Page::Progress);
    let is_radio_group = memo(move || page.get() == Page::RadioGroup);
    let is_separator = memo(move || page.get() == Page::Separator);
    let is_skeleton = memo(move || page.get() == Page::Skeleton);
    let is_slider = memo(move || page.get() == Page::Slider);
    let is_spinner = memo(move || page.get() == Page::Spinner);
    let is_switch = memo(move || page.get() == Page::Switch);
    let is_textarea = memo(move || page.get() == Page::Textarea);
    let is_toggle = memo(move || page.get() == Page::Toggle);
    let is_toggle_group = memo(move || page.get() == Page::ToggleGroup);

    let toggle_theme = move || {
        let next = !dark.get();
        let _ = window.set_appearance(if next {
            Appearance::Dark
        } else {
            Appearance::Light
        });
    };

    view! {
        <view
            dir={dir_attr}
            style:--font-size-root={root_font_size}
            class="w-full h-screen flex flex-row bg-background text-foreground overflow-hidden"
        >
            <AnnouncerHost announcer={announcer} />

            <view
                aria:label="Gallery navigation"
                class="w-60 shrink-0 h-full flex flex-col gap-5 p-4 border-e border-sidebar-border bg-sidebar text-sidebar-foreground"
            >
                <view class="flex flex-row items-center gap-2.5 px-1 bg-transparent">
                    <view class="size-7 rounded-md bg-sidebar-primary text-sidebar-primary-foreground flex items-center justify-center shrink-0">
                        <icon glyph={zenui::icons::LAYOUT_DASHBOARD} class="size-4 stroke-2" />
                    </view>
                    <view class="flex flex-col bg-transparent">
                        <text class="text-sm font-semibold text-sidebar-foreground">"ZenUI Gallery"</text>
                        <text class="text-[11px] text-muted-foreground">"shadcn nova Workbench"</text>
                    </view>
                </view>

                <Separator />

                <view class="flex-1 min-h-0 overflow-y-auto bg-transparent">
                    <view class="flex flex-col gap-5 p-1 pe-4 pb-4 bg-transparent">
                        <view class="flex flex-col gap-1 bg-transparent">
                            <text class="px-2 py-1 text-[11px] font-semibold text-muted-foreground">
                                {PageSection::Foundations.title()}
                            </text>
                            <SidebarNavItem page={Page::Icons} active_page={page} />
                        </view>

                        <view class="flex flex-col gap-1 bg-transparent">
                            <text class="px-2 py-1 text-[11px] font-semibold text-muted-foreground">
                                {PageSection::Components.title()}
                            </text>
                            <SidebarNavItem page={Page::Alert} active_page={page} />
                            <SidebarNavItem page={Page::AspectRatio} active_page={page} />
                            <SidebarNavItem page={Page::Avatar} active_page={page} />
                            <SidebarNavItem page={Page::Badge} active_page={page} />
                            <SidebarNavItem page={Page::Button} active_page={page} />
                            <SidebarNavItem page={Page::ButtonGroup} active_page={page} />
                            <SidebarNavItem page={Page::Card} active_page={page} />
                            <SidebarNavItem page={Page::Checkbox} active_page={page} />
                            <SidebarNavItem page={Page::Empty} active_page={page} />
                            <SidebarNavItem page={Page::Field} active_page={page} />
                            <SidebarNavItem page={Page::Input} active_page={page} />
                            <SidebarNavItem page={Page::InputGroup} active_page={page} />
                            <SidebarNavItem page={Page::Item} active_page={page} />
                            <SidebarNavItem page={Page::Kbd} active_page={page} />
                            <SidebarNavItem page={Page::Label} active_page={page} />
                            <SidebarNavItem page={Page::Marker} active_page={page} />
                            <SidebarNavItem page={Page::NativeSelect} active_page={page} />
                            <SidebarNavItem page={Page::Progress} active_page={page} />
                            <SidebarNavItem page={Page::RadioGroup} active_page={page} />
                            <SidebarNavItem page={Page::Separator} active_page={page} />
                            <SidebarNavItem page={Page::Skeleton} active_page={page} />
                            <SidebarNavItem page={Page::Slider} active_page={page} />
                            <SidebarNavItem page={Page::Spinner} active_page={page} />
                            <SidebarNavItem page={Page::Switch} active_page={page} />
                            <SidebarNavItem page={Page::Textarea} active_page={page} />
                            <SidebarNavItem page={Page::Toggle} active_page={page} />
                            <SidebarNavItem page={Page::ToggleGroup} active_page={page} />
                        </view>
                    </view>
                </view>
            </view>

            <view class="flex-1 flex flex-col min-w-0 min-h-0 bg-transparent">
                <view class="h-14 shrink-0 px-6 border-b border-border flex flex-row items-center justify-between gap-4 bg-background">
                    <view class="flex flex-col min-w-0 bg-transparent">
                        <text class="text-base font-semibold text-foreground">{move || page.get().title().to_owned()}</text>
                        <text class="text-xs text-muted-foreground truncate">{move || page.get().subtitle().to_owned()}</text>
                    </view>

                    <view class="flex flex-row items-center gap-2 shrink-0 bg-transparent">
                        <Button
                            aria:label="Cycle text scale"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Sm}
                            on:click={move || text_scale.set(text_scale.get().next())}
                        >
                            <text>{move || format!("Scale {}", text_scale.get().label())}</text>
                        </Button>

                        <Button
                            aria:label="Toggle direction"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Sm}
                            class="aria-pressed:bg-accent aria-pressed:text-accent-foreground"
                            aria:pressed={rtl}
                            on:click={move || rtl.set(!rtl.get())}
                        >
                            <icon glyph={zenui::icons::ARROW_LEFT_RIGHT} data:icon="inline-start" />
                            <text>{move || if rtl.get() { "RTL".to_owned() } else { "LTR".to_owned() }}</text>
                        </Button>

                        <Button
                            aria:label="Toggle theme"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Sm}
                            on:click={move || toggle_theme()}
                        >
                            <Show
                                when={dark}
                                fallback={move || view! {
                                    <icon glyph={zenui::icons::MOON} data:icon="inline-start" />
                                }}
                            >
                                <icon glyph={zenui::icons::SUN} data:icon="inline-start" />
                            </Show>
                            <text>{move || if dark.get() { "Light Mode".to_owned() } else { "Dark Mode".to_owned() }}</text>
                        </Button>
                    </view>
                </view>

                <view class="flex-1 min-h-0 p-5 overflow-hidden bg-transparent">
                    <Show when={is_icons}>
                        <IconsPage />
                    </Show>
                    <Show when={is_alert}>
                        <AlertPage />
                    </Show>
                    <Show when={is_aspect_ratio}>
                        <AspectRatioPage />
                    </Show>
                    <Show when={is_avatar}>
                        <AvatarPage />
                    </Show>
                    <Show when={is_badge}>
                        <BadgePage />
                    </Show>
                    <Show when={is_button}>
                        <ButtonPage />
                    </Show>
                    <Show when={is_button_group}>
                        <ButtonGroupPage />
                    </Show>
                    <Show when={is_card}>
                        <CardPage />
                    </Show>
                    <Show when={is_checkbox}>
                        <CheckboxPage />
                    </Show>
                    <Show when={is_empty}>
                        <EmptyPage />
                    </Show>
                    <Show when={is_field}>
                        <FieldPage />
                    </Show>
                    <Show when={is_input}>
                        <InputPage />
                    </Show>
                    <Show when={is_input_group}>
                        <InputGroupPage />
                    </Show>
                    <Show when={is_item}>
                        <ItemPage />
                    </Show>
                    <Show when={is_kbd}>
                        <KbdPage />
                    </Show>
                    <Show when={is_label}>
                        <LabelPage />
                    </Show>
                    <Show when={is_marker}>
                        <MarkerPage />
                    </Show>
                    <Show when={is_native_select}>
                        <NativeSelectPage direction={direction} />
                    </Show>
                    <Show when={is_progress}>
                        <ProgressPage />
                    </Show>
                    <Show when={is_radio_group}>
                        <RadioGroupPage direction={direction} />
                    </Show>
                    <Show when={is_separator}>
                        <SeparatorPage />
                    </Show>
                    <Show when={is_skeleton}>
                        <SkeletonPage />
                    </Show>
                    <Show when={is_slider}>
                        <SliderPage direction={direction} />
                    </Show>
                    <Show when={is_spinner}>
                        <SpinnerPage />
                    </Show>
                    <Show when={is_switch}>
                        <SwitchPage />
                    </Show>
                    <Show when={is_textarea}>
                        <TextareaPage />
                    </Show>
                    <Show when={is_toggle}>
                        <TogglePage />
                    </Show>
                    <Show when={is_toggle_group}>
                        <ToggleGroupPage direction={direction} />
                    </Show>
                </view>
            </view>
        </view>
    }
}

#[component]
fn SidebarNavItem(page: Page, active_page: Signal<Page>) -> MountResult<MountPlan> {
    let selected = memo(move || active_page.get() == page);
    let label = format!("{} page", page.title());
    view! {
        <Button
            aria:label={once(label)}
            variant={ButtonVariant::Ghost}
            size={ButtonSize::Default}
            class="w-full justify-start aria-pressed:bg-sidebar-accent aria-pressed:text-sidebar-accent-foreground"
            aria:pressed={selected}
            on:click={move || active_page.set(page)}
        >
            <icon glyph={page.icon()} data:icon="inline-start" />
            <text>{page.title()}</text>
        </Button>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_render::{InteractionPaths, Scene, SceneEnv, Viewport};

    #[test]
    fn icons_gallery_filters_selects_and_toggles_global_controls() {
        let mut runtime = Runtime::new();
        let window = open_gallery_window(&mut runtime).expect("open gallery window");
        let snapshot = runtime.presentation_of(window).expect("initial snapshot");

        assert!(snapshot.find_label("chevron-right").is_some());
        assert!(snapshot.find_label("triangle-alert").is_some());
        assert!(snapshot.find_label("Select custom app-mark icon").is_some());
        assert!(
            snapshot
                .find_label("Selected icon button preview")
                .is_some()
        );
        assert!(
            runtime.texts().iter().any(|text| text == "Dark Mode"),
            "initial light appearance shows Dark Mode toggle label"
        );
        assert!(runtime.texts().iter().any(|text| text == "LTR"));
        assert!(runtime.texts().iter().any(|text| text == "Scale 100%"));

        // 先对初始快照构建场景，确认内建展示卡片、自定义 icon_svg! 与完整 1,594 目录均可解析。
        assert!(zenui_icons_lucide_catalog::ALL_CANONICAL.len() >= 1550);
        let env = SceneEnv::default().with_icons(crate::gallery_icons());
        let viewport = Viewport::new(1280.0, 840.0, 1.0).expect("viewport");
        let full_scene = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
            .expect("full unfiltered gallery scene builds cleanly");
        let icon_elements = full_scene
            .elements()
            .iter()
            .filter(|element| element.visual() == zenui_render::Visual::Icon)
            .count();
        assert!(
            icon_elements > 50,
            "gallery icons page renders featured Lucide icons + custom icon_svg! + button previews, got {icon_elements}"
        );

        // 搜索不在初始精选表中的规范图标（`a-arrow-down`）与官方别名（`loader-2`），确认卡片真实挂载且摘要计数严格一致。
        runtime
            .input("Filter icons", "a-arrow-down")
            .expect("search non-featured canonical icon");
        let searched = runtime.presentation_of(window).expect("searched snapshot");
        assert!(
            searched.find_label("a-arrow-down").is_some(),
            "searching a non-featured canonical icon must mount its card in the grid"
        );
        assert!(
            runtime
                .texts()
                .iter()
                .any(|text| text.starts_with("Showing 1 of 1 matching Lucide icons")),
            "summary counter must match mounted card count"
        );
        runtime
            .input("Filter icons", "loader-2")
            .expect("search alias icon");
        let alias_searched = runtime.presentation_of(window).expect("alias snapshot");
        assert!(
            alias_searched.find_label("loader-2").is_some(),
            "searching an official alias must mount its card in the grid"
        );
        runtime
            .click_label("Clear search")
            .expect("clear icon search");

        // 切换到 shadcn Core 筛选，过滤掉非核心图标。
        runtime
            .click_label("Filter shadcn core icons")
            .expect("filter shadcn core");
        let filtered = runtime.presentation_of(window).expect("filtered snapshot");
        assert!(filtered.find_label("triangle-alert").is_some());
        assert!(filtered.find_label("car").is_none());

        // 点击图标卡片、尺寸按钮与全部全局顶栏开关（Dark、RTL、Text Scale 125%）。
        runtime
            .click_label("triangle-alert")
            .expect("select triangle-alert");
        runtime.click_label("Size 32px").expect("select 32px");
        runtime.click_label("Toggle theme").expect("toggle dark");
        runtime.click_label("Toggle direction").expect("toggle rtl");
        runtime
            .click_label("Cycle text scale")
            .expect("cycle text scale");

        let dark_rtl_snap = runtime.presentation_of(window).expect("dark rtl snapshot");
        assert_eq!(dark_rtl_snap.appearance(), Appearance::Dark);
        assert!(runtime.texts().iter().any(|text| text == "Light Mode"));
        assert!(runtime.texts().iter().any(|text| text == "RTL"));
        assert!(runtime.texts().iter().any(|text| text == "Scale 125%"));
        assert!(
            runtime
                .texts()
                .iter()
                .any(|text| text.contains("TRIANGLE_ALERT") && text.contains("size-8")),
            "inspector snippet updates to the clicked icon and active size"
        );

        let light_bg = full_scene
            .elements()
            .first()
            .map(|el| el.computed_style().paint.background_color);
        let dark_scene = Scene::build_with(
            &dark_rtl_snap,
            viewport,
            &env.with_theme(zenui::style::theme::Theme::dark())
                .with_direction(zenui_render::Direction::Rtl),
            &InteractionPaths::default(),
        )
        .expect("dark RTL scaled gallery scene builds cleanly");
        assert!(dark_scene.elements().len() > 20);
        let dark_bg = dark_scene
            .elements()
            .first()
            .map(|el| el.computed_style().paint.background_color);
        assert_ne!(
            light_bg, dark_bg,
            "dark theme scene must resolve a distinct root background from light theme"
        );
        assert_eq!(
            dark_rtl_snap
                .elements()
                .next()
                .and_then(|el| el.attr("dir"))
                .and_then(|attr| attr.as_text()),
            Some("rtl"),
            "RTL toggle must publish dir=\"rtl\" on the gallery root element"
        );

        // 搜索归零后关闭并重新打开 gallery 窗口：网格卡片与摘要必须同步重置为 93 个精选图标，绝不残留旧筛选结果。
        runtime
            .input("Filter icons", "zzz-no-match")
            .expect("search empty result");
        let empty_snap = runtime.presentation_of(window).expect("empty snapshot");
        assert!(empty_snap.find_label("chevron-right").is_none());
        runtime.close_window(window).expect("close gallery window");
        let reopened = runtime.show(GALLERY_WINDOW).expect("reopen gallery window");
        let reopened_snap = runtime
            .presentation_of(reopened)
            .expect("reopened snapshot");
        assert!(
            reopened_snap.find_label("chevron-right").is_some(),
            "reopened gallery window must reset icon grid cards alongside fresh query/filter"
        );
        assert!(
            runtime
                .texts()
                .iter()
                .any(|text| text.starts_with("Showing 93 featured of")),
            "reopened gallery summary must match freshly mounted featured icon cards"
        );
    }

    #[test]
    fn gallery_app_mounts_cleanly_inside_show_staging_without_structure_write_rejection() {
        let mut runtime = Runtime::new();
        runtime
            .declare_windows(|catalog| {
                catalog.window(
                    WindowSpec::new("staged-gallery").primary().sized(1280, 840),
                    |window| {
                        view! {
                            <Show when={once(true)}>
                                <GalleryApp window={window} options={GalleryLaunchOptions::default()} />
                            </Show>
                        }
                    },
                )?;
                Ok(())
            })
            .expect("declare staged gallery");
        let win = runtime
            .show("staged-gallery")
            .expect("GalleryApp must mount inside <Show> staging without RowStore write errors");
        let snap = runtime.presentation_of(win).expect("staged snapshot");
        assert!(snap.find_label("chevron-right").is_some());
        assert!(snap.find_label("Icon inspector").is_some());
    }

    #[test]
    fn button_gallery_page_navigates_drives_playground_form_and_builds_scenes() {
        let mut runtime = Runtime::new();
        let window = open_gallery_window(&mut runtime).expect("open gallery window");

        // 通过侧栏切到 Components -> Button 页。
        runtime
            .click_label("Button page")
            .expect("navigate to Button page");
        let snap = runtime
            .presentation_of(window)
            .expect("button page snapshot");
        assert!(snap.find_label("Playground target button").is_some());
        assert!(snap.find_label("Form Submit Button").is_some());
        assert!(snap.find_label("Polymorphic Link Button").is_some());
        assert_eq!(Page::from_name("button"), Some(Page::Button));

        // 1. Playground 点击计数 + 变体/尺寸切换 + 实时代码片段同步。
        runtime
            .click_label("Playground target button")
            .expect("activate playground button");
        assert!(
            runtime.texts().iter().any(|t| t == "Activated 1 times"),
            "clicking playground button increments activation telemetry"
        );

        runtime
            .click_label("Select variant destructive")
            .expect("select destructive");
        runtime.click_label("Select size lg").expect("select lg");
        runtime
            .click_label("Toggle Pending (1s announce)")
            .expect("toggle pending");
        assert!(
            runtime.texts().iter().any(|t| {
                t.contains("ButtonVariant::Destructive")
                    && t.contains("ButtonSize::Lg")
                    && t.contains("pending={true}")
            }),
            "live snippet reflects variant, size, and pending toggles"
        );
        // pending 态阻断再次激活。
        runtime
            .click_label("Playground target button")
            .expect("pending blocks activation");
        assert!(
            runtime.texts().iter().any(|t| t == "Activated 1 times"),
            "pending playground button blocks click activation"
        );

        // 2. 表单集成：type="button" 不提交，Submit 提交，Reset 重置。
        let plain = runtime
            .presentation_of(window)
            .expect("snap")
            .find_label("Form Plain Button")
            .expect("plain btn")
            .id();
        runtime.activate_node(plain).expect("activate plain");
        assert!(
            runtime
                .texts()
                .iter()
                .any(|t| t.contains("Submits: 0 · Resets: 0")),
            "ButtonType::Button must never submit the form"
        );
        runtime
            .click_label("Form Submit Button")
            .expect("submit form");
        runtime
            .click_label("Form Reset Button")
            .expect("reset form");
        assert!(
            runtime
                .texts()
                .iter()
                .any(|t| t.contains("Submits: 1 · Resets: 1")),
            "Submit and Reset buttons drive ancestor <form> natively"
        );

        // 3. 多态 render 链接与 button_variants_part 均可激活并构建完整场景（Light + Dark + RTL）。
        runtime
            .click_label("Polymorphic Link Button")
            .expect("click polymorphic link");
        runtime
            .click_label("Direct Part Link")
            .expect("click direct part link");
        assert!(
            runtime
                .texts()
                .iter()
                .any(|t| t == "Polymorphic activations: 2")
        );

        let viewport = Viewport::new(1280.0, 840.0, 1.0).expect("viewport");
        let env = SceneEnv::default().with_icons(crate::gallery_icons());
        let button_snap = runtime
            .presentation_of(window)
            .expect("button page final snapshot");
        let playground_id = button_snap
            .find_label("Playground target button")
            .expect("playground button")
            .id();
        let light_scene =
            Scene::build_with(&button_snap, viewport, &env, &InteractionPaths::default())
                .expect("button gallery light scene builds cleanly");
        assert!(light_scene.elements().len() > 60);
        let height_100 = light_scene
            .elements()
            .iter()
            .find(|el| el.id() == playground_id)
            .expect("playground element at 100%")
            .rect()
            .height;

        // 切换 Text Scale 100% -> 125%，rem 驱动的按钮高度按比例放大。
        runtime
            .click_label("Cycle text scale")
            .expect("scale to 125%");
        let scaled_snap = runtime
            .presentation_of(window)
            .expect("scaled button snapshot");
        let scaled_scene =
            Scene::build_with(&scaled_snap, viewport, &env, &InteractionPaths::default())
                .expect("scaled button scene builds cleanly");
        let height_125 = scaled_scene
            .elements()
            .iter()
            .find(|el| el.id() == playground_id)
            .expect("playground element at 125%")
            .rect()
            .height;
        assert!(
            height_125 > height_100 + 2.0,
            "125% --font-size-root must grow rem-based button height ({height_100} -> {height_125})"
        );

        runtime.click_label("Toggle theme").expect("dark");
        runtime.click_label("Toggle direction").expect("rtl");
        let dark_rtl_snap = runtime
            .presentation_of(window)
            .expect("button page dark rtl snapshot");
        let dark_rtl_scene = Scene::build_with(
            &dark_rtl_snap,
            viewport,
            &env.with_theme(zenui::style::theme::Theme::dark())
                .with_direction(zenui_render::Direction::Rtl),
            &InteractionPaths::default(),
        )
        .expect("button gallery dark RTL scene builds cleanly");
        assert!(dark_rtl_scene.elements().len() > 60);
        assert_eq!(
            dark_rtl_snap
                .elements()
                .next()
                .and_then(|el| el.attr("dir"))
                .and_then(|attr| attr.as_text()),
            Some("rtl"),
            "Button page RTL toggle must propagate dir=\"rtl\""
        );
    }

    #[test]
    fn display_primitives_gallery_pages_navigate_interact_and_build_scenes() {
        let mut runtime = Runtime::new();
        let window = open_gallery_window(&mut runtime).expect("open gallery window");
        let viewport = Viewport::new(1280.0, 840.0, 1.0).expect("viewport");
        let light_env = SceneEnv::default()
            .with_icons(crate::gallery_icons())
            .with_images(crate::gallery_images());
        let dark_rtl_env = SceneEnv::default()
            .with_icons(crate::gallery_icons())
            .with_images(crate::gallery_images())
            .with_theme(zenui::style::theme::Theme::dark())
            .with_direction(zenui_render::Direction::Rtl);

        let pages = [
            (Page::AspectRatio, "Aspect Ratio page", "Aspect ratio 4:3"),
            (Page::Avatar, "Avatar page", "Avatar status error"),
            (
                Page::ButtonGroup,
                "Button Group page",
                "ButtonGroup vertical",
            ),
            (Page::Card, "Card page", "Card size sm"),
            (Page::Empty, "Empty page", "Empty media default"),
            (Page::Item, "Item page", "Item size xs"),
            (
                Page::Badge,
                "Badge page",
                "Select badge variant destructive",
            ),
            (Page::Alert, "Alert page", "Toggle destructive alert"),
            (Page::Kbd, "Kbd page", "Toggle tooltip surface preview"),
            (Page::Label, "Label page", "Toggle group disabled"),
            (Page::Marker, "Marker page", "Marker variant border"),
            (Page::Progress, "Progress page", "Progress 100%"),
            (Page::Separator, "Separator page", "Separator vertical"),
            (Page::Skeleton, "Skeleton page", "Toggle skeleton pulse"),
            (Page::Spinner, "Spinner page", "Toggle busy button"),
        ];

        for (page, nav_label, interactive_label) in pages {
            assert_eq!(Page::from_name(page.name()), Some(page));
            runtime.click_label(nav_label).expect(nav_label);
            runtime
                .click_label(interactive_label)
                .expect(interactive_label);

            let snap = runtime.presentation_of(window).expect("page snapshot");
            match page {
                Page::AspectRatio => {
                    assert!(
                        runtime.texts().iter().any(|t| t == "--ratio: 4 / 3"),
                        "clicking 4:3 preset must update AspectRatio telemetry"
                    );
                }
                Page::Avatar => {
                    let av = snap
                        .find_label("Playground avatar")
                        .expect("playground avatar");
                    assert_eq!(
                        av.attr("data-loading-status").and_then(|a| a.as_text()),
                        Some("error"),
                        "clicking Avatar status error must flip data-loading-status to error"
                    );
                }
                Page::ButtonGroup => {
                    let bg = snap
                        .find_label("Playground button group")
                        .expect("playground button group");
                    assert_eq!(
                        bg.attr("data-orientation").and_then(|a| a.as_text()),
                        Some("vertical"),
                        "clicking ButtonGroup vertical must flip data-orientation to vertical"
                    );
                }
                Page::Card => {
                    let card = snap.find_label("Playground card").expect("playground card");
                    assert_eq!(
                        card.attr("data-size").and_then(|a| a.as_text()),
                        Some("sm"),
                        "clicking Card size sm must flip data-size to sm"
                    );
                }
                Page::Empty => {
                    let media = snap
                        .find_label("Playground empty media")
                        .expect("playground empty media");
                    assert_eq!(
                        media.attr("data-variant").and_then(|a| a.as_text()),
                        Some("default"),
                        "clicking Empty media default must switch EmptyMedia to default variant"
                    );
                }
                Page::Item => {
                    let item = snap.find_label("Playground item").expect("playground item");
                    assert_eq!(
                        item.attr("data-size").and_then(|a| a.as_text()),
                        Some("xs"),
                        "clicking Item size xs must flip Playground item data-size to xs"
                    );
                }
                Page::Badge => {
                    let badge = snap
                        .find_label("Playground badge")
                        .expect("playground badge");
                    assert_eq!(
                        badge.attr("data-variant").and_then(|a| a.as_text()),
                        Some("destructive"),
                        "clicking destructive variant must flip Playground badge data-variant"
                    );
                }
                Page::Alert => {
                    let alert = snap
                        .find_label("Playground alert")
                        .expect("playground alert");
                    assert_eq!(
                        alert.attr("data-variant").and_then(|a| a.as_text()),
                        Some("destructive"),
                        "clicking Toggle destructive alert must flip Playground alert data-variant"
                    );
                }
                Page::Kbd => {
                    assert!(
                        snap.find_label("Tooltip Kbd Ctrl").is_none(),
                        "toggling Tooltip Surface Preview off must unmount tooltip preview"
                    );
                }
                Page::Label => {
                    let group = snap
                        .find_label("Disabled group container")
                        .expect("group container");
                    assert_eq!(
                        group.attr("data-disabled").and_then(|a| a.as_bool()),
                        Some(true),
                        "toggling group disabled must publish boolean data-disabled on group"
                    );
                }
                Page::Marker => {
                    let marker = snap
                        .find_label("Playground marker")
                        .expect("playground marker");
                    assert_eq!(
                        marker.attr("data-variant").and_then(|a| a.as_text()),
                        Some("border"),
                        "clicking Marker variant border must flip Playground marker to border"
                    );
                }
                Page::Progress => {
                    let prog = snap
                        .find_label("Playground progress")
                        .expect("playground progress");
                    assert_eq!(
                        prog.attr("data-complete").and_then(|a| a.as_bool()),
                        Some(true),
                        "clicking Progress 100% must publish data-complete on Playground progress"
                    );
                }
                Page::Separator => {
                    let sep = snap
                        .find_label("Playground separator")
                        .expect("playground separator");
                    assert_eq!(
                        sep.attr("data-orientation").and_then(|a| a.as_text()),
                        Some("vertical"),
                        "clicking Separator vertical must flip Playground separator to vertical"
                    );
                }
                Page::Skeleton => {
                    assert!(
                        runtime
                            .texts()
                            .iter()
                            .any(|t| t == "Pulse: Off (animate-none)"),
                        "toggling skeleton pulse must update toggle button label"
                    );
                }
                Page::Spinner => {
                    assert!(
                        runtime.texts().iter().any(|t| t == "Start Busy"),
                        "toggling busy button off must flip label to Start Busy"
                    );
                }
                Page::Icons
                | Page::Button
                | Page::Checkbox
                | Page::Field
                | Page::Input
                | Page::InputGroup
                | Page::NativeSelect
                | Page::RadioGroup
                | Page::Slider
                | Page::Switch
                | Page::Textarea
                | Page::Toggle
                | Page::ToggleGroup => {}
            }

            let light =
                Scene::build_with(&snap, viewport, &light_env, &InteractionPaths::default())
                    .expect("light scene builds cleanly");
            assert!(
                light.elements().len() > 15,
                "{page:?} light scene must render rich element tree"
            );
            let dark_rtl =
                Scene::build_with(&snap, viewport, &dark_rtl_env, &InteractionPaths::default())
                    .expect("dark RTL scene builds cleanly");
            assert!(
                dark_rtl.elements().len() > 15,
                "{page:?} dark RTL scene must render rich element tree"
            );
        }

        // 在展示页上再验证顶栏 Text Scale 100% -> 125% 缩放同步。
        runtime.click_label("Card page").expect("back to Card page");
        let card_100_snap = runtime.presentation_of(window).expect("card 100%");
        let card_100 = Scene::build_with(
            &card_100_snap,
            viewport,
            &light_env,
            &InteractionPaths::default(),
        )
        .expect("card 100% scene");
        let card_id = card_100_snap
            .find_label("Playground card")
            .expect("playground card")
            .id();
        let h100 = card_100.node(card_id).expect("card node").rect().height;

        runtime
            .click_label("Cycle text scale")
            .expect("scale card page to 125%");
        let card_125_snap = runtime.presentation_of(window).expect("card 125%");
        let card_125 = Scene::build_with(
            &card_125_snap,
            viewport,
            &light_env,
            &InteractionPaths::default(),
        )
        .expect("card 125% scene");
        let h125 = card_125.node(card_id).expect("card node 125").rect().height;
        assert!(
            h125 > h100 + 8.0,
            "125% text scale must grow rem-based Card height ({h100} -> {h125})"
        );
    }

    #[test]
    fn gallery_card_and_button_pages_stay_zero_vello_and_zero_scratch() {
        use zenui_render::zenui_gpu::{RenderDevice, TextureFormat};
        use zenui_render::{
            GpuContext, GpuRenderer, PaintCache, PersistentTarget, RenderError, RenderTargetConfig,
            SceneCache,
        };

        let context = match GpuContext::new() {
            Ok(ctx) => ctx,
            Err(RenderError::NoAdapter | RenderError::NoDevice { .. }) => return,
            Err(error) => panic!("unexpected GPU context error: {error}"),
        };

        let mut runtime = Runtime::new();
        let window = open_gallery_window_with(
            &mut runtime,
            GalleryLaunchOptions::new().initial_page(Page::Card),
        )
        .expect("open gallery on Card page");
        let viewport = Viewport::new(1280.0, 840.0, 1.0).expect("viewport");
        let env = SceneEnv::default()
            .with_icons(crate::gallery_icons())
            .with_images(crate::gallery_images());
        let paths = InteractionPaths::default();
        let mut sc_cache = SceneCache::new();
        let mut renderer = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 1280, 840).expect("cfg"),
        );
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();

        // 1. 真实 `zenui-gallery --page=card`（含侧栏、顶栏、CardHeader border-b、Badge、虚线预览区与按钮）
        let card_snap = runtime.presentation_of(window).expect("card snapshot");
        let card_scene = Scene::build_cached(&card_snap, viewport, &env, &paths, &mut sc_cache)
            .expect("card scene");
        {
            let dev = context.backend_device();
            let mut rec = dev.create_command_recorder(Some("gallery card page"));
            let stats = renderer
                .render_prepared_persistent_with_recorder(
                    &card_scene,
                    &mut paint,
                    &mut persistent,
                    &mut rec,
                )
                .expect("render gallery Card page");
            dev.submit(dev.finish_recorder(rec))
                .expect("submit gallery Card page");
            persistent.commit_submitted(1, !stats.partial_encode());
            paint.commit();
        }
        assert!(
            renderer.last_sparse_strip_count() == 0 && renderer.last_isolation_layer_count() == 0,
            "real GalleryApp Page::Card must render 100% Pure Tier-0 SDF"
        );
        assert!(
            renderer.last_sdf_sprite_count() > 0,
            "real GalleryApp Page::Card must rasterize text/icons through R8Unorm SDF atlas"
        );
        assert!(
            !persistent.has_scratch_texture(),
            "real GalleryApp Page::Card must not allocate persistent scratch_texture"
        );

        // 2. 切换至真实 `zenui-gallery --page=button`（含 6 个 opacity-50 旋转 loader-2 按钮与 ButtonGroup）
        //    先推进 200ms 待侧栏导航按钮 150ms `transition-all` 结束后建立稳态基线，再连续推进 16ms 旋转帧。
        runtime
            .click_label("Button page")
            .expect("open Button page");
        let btn_snap = runtime.presentation_of(window).expect("button snapshot");
        for (idx, step_ms) in [0_u64, 200, 120, 16, 16, 16].into_iter().enumerate() {
            if step_ms > 0 {
                sc_cache.advance(Duration::from_millis(step_ms));
            }
            let btn_scene = Scene::build_cached(&btn_snap, viewport, &env, &paths, &mut sc_cache)
                .expect("button scene");
            let dev = context.backend_device();
            let mut rec = dev.create_command_recorder(Some("gallery button page"));
            let stats = renderer
                .render_prepared_persistent_with_recorder(
                    &btn_scene,
                    &mut paint,
                    &mut persistent,
                    &mut rec,
                )
                .expect("render gallery Button page");
            dev.submit(dev.finish_recorder(rec))
                .expect("submit gallery Button page");
            persistent.commit_submitted(idx as u64 + 2, !stats.partial_encode());
            paint.commit();
            if step_ms == 16 {
                assert!(
                    btn_scene.is_incremental_patch(),
                    "Button page spinner tick (+16ms) must take Tier-1C incremental patch (stats={:?})",
                    btn_scene.layout_stats()
                );
                assert!(
                    stats.partial_encode(),
                    "Button page spinner tick (+16ms) must take pure-SDF partial encode"
                );
            }
        }
        assert!(
            renderer.last_sparse_strip_count() == 0 && renderer.last_isolation_layer_count() == 0,
            "real GalleryApp Page::Button (with 6 spinning opacity-50 buttons) must render 100% Pure Tier-0 SDF"
        );
        assert!(
            !persistent.has_scratch_texture(),
            "real GalleryApp Page::Button pure-SDF partial ticks must never allocate scratch_texture"
        );
    }

    #[test]
    fn selection_toggle_slider_gallery_pages_navigate_interact_and_build_scenes() {
        let mut runtime = Runtime::new();
        let window = open_gallery_window(&mut runtime).expect("open gallery window");
        let viewport = Viewport::new(1280.0, 840.0, 1.0).expect("viewport");
        let light_env = SceneEnv::default()
            .with_icons(crate::gallery_icons())
            .with_images(crate::gallery_images());
        let dark_rtl_env = SceneEnv::default()
            .with_icons(crate::gallery_icons())
            .with_images(crate::gallery_images())
            .with_theme(zenui::style::theme::Theme::dark())
            .with_direction(zenui_render::Direction::Rtl);

        // 1. Checkbox: 三态“全选”激活后三子项全部选中。
        assert_eq!(Page::from_name("checkbox"), Some(Page::Checkbox));
        runtime.click_label("Checkbox page").expect("checkbox page");
        let snap = runtime.presentation_of(window).expect("checkbox snap");
        assert_eq!(
            snap.find_label("All notifications")
                .expect("all notifications")
                .semantics()
                .state(SnapshotState::Indeterminate),
            Some(true)
        );
        runtime
            .click_label("All notifications")
            .expect("toggle select all");
        let snap = runtime
            .presentation_of(window)
            .expect("checkbox snap after");
        assert_eq!(
            snap.find_label("All notifications")
                .expect("all notifications")
                .checked(),
            Some(true)
        );
        assert!(
            Scene::build_with(&snap, viewport, &light_env, &InteractionPaths::default())
                .expect("checkbox light scene")
                .elements()
                .len()
                > 15
        );
        assert!(
            Scene::build_with(&snap, viewport, &dark_rtl_env, &InteractionPaths::default())
                .expect("checkbox dark rtl scene")
                .elements()
                .len()
                > 15
        );

        // 2. Switch: 点击 Airplane Mode 翻转开关状态。
        assert_eq!(Page::from_name("switch"), Some(Page::Switch));
        runtime.click_label("Switch page").expect("switch page");
        runtime.click_label("Airplane Mode").expect("toggle switch");
        let snap = runtime.presentation_of(window).expect("switch snap");
        assert_eq!(
            snap.find_label("Airplane Mode")
                .expect("airplane mode")
                .checked(),
            Some(true)
        );
        assert!(
            Scene::build_with(&snap, viewport, &light_env, &InteractionPaths::default())
                .expect("switch light scene")
                .elements()
                .len()
                > 15
        );
        assert!(
            Scene::build_with(&snap, viewport, &dark_rtl_env, &InteractionPaths::default())
                .expect("switch dark rtl scene")
                .elements()
                .len()
                > 15
        );

        // 3. RadioGroup: 点击 Compact density 切换组值。
        assert_eq!(Page::from_name("radio-group"), Some(Page::RadioGroup));
        runtime
            .click_label("Radio Group page")
            .expect("radio group page");
        runtime
            .click_label("Compact density")
            .expect("select compact");
        let snap = runtime.presentation_of(window).expect("radio snap");
        assert_eq!(
            snap.find_label("Compact density")
                .expect("compact radio")
                .semantics()
                .state(SnapshotState::Selected),
            Some(true)
        );
        assert!(
            Scene::build_with(&snap, viewport, &light_env, &InteractionPaths::default())
                .expect("radio light scene")
                .elements()
                .len()
                > 15
        );
        assert!(
            Scene::build_with(&snap, viewport, &dark_rtl_env, &InteractionPaths::default())
                .expect("radio dark rtl scene")
                .elements()
                .len()
                > 15
        );

        // 4. Toggle: 点击 Toggle italic 翻转 pressed 语义。
        assert_eq!(Page::from_name("toggle"), Some(Page::Toggle));
        runtime.click_label("Toggle page").expect("toggle page");
        runtime.click_label("Toggle italic").expect("toggle italic");
        let snap = runtime.presentation_of(window).expect("toggle snap");
        assert_eq!(
            snap.find_label("Toggle italic")
                .expect("toggle italic")
                .semantics()
                .state(SnapshotState::Pressed),
            Some(true)
        );
        assert!(
            Scene::build_with(&snap, viewport, &light_env, &InteractionPaths::default())
                .expect("toggle light scene")
                .elements()
                .len()
                > 15
        );
        assert!(
            Scene::build_with(&snap, viewport, &dark_rtl_env, &InteractionPaths::default())
                .expect("toggle dark rtl scene")
                .elements()
                .len()
                > 15
        );

        // 5. ToggleGroup: 多选点击 Italic + 单选点击 Align center。
        assert_eq!(Page::from_name("toggle-group"), Some(Page::ToggleGroup));
        runtime
            .click_label("Toggle Group page")
            .expect("toggle group page");
        runtime.click_label("Italic").expect("press italic");
        runtime
            .click_label("Align center")
            .expect("press align center");
        let snap = runtime.presentation_of(window).expect("toggle group snap");
        assert_eq!(
            snap.find_label("Italic")
                .expect("italic item")
                .semantics()
                .state(SnapshotState::Pressed),
            Some(true)
        );
        assert_eq!(
            snap.find_label("Align center")
                .expect("align center item")
                .semantics()
                .state(SnapshotState::Pressed),
            Some(true)
        );
        assert!(
            Scene::build_with(&snap, viewport, &light_env, &InteractionPaths::default())
                .expect("toggle group light scene")
                .elements()
                .len()
                > 15
        );
        assert!(
            Scene::build_with(&snap, viewport, &dark_rtl_env, &InteractionPaths::default())
                .expect("toggle group dark rtl scene")
                .elements()
                .len()
                > 15
        );

        // 6. Slider: 键盘递增 Master Volume 与 Minimum price，验证响应式百分比场景构建。
        assert_eq!(Page::from_name("slider"), Some(Page::Slider));
        runtime.click_label("Slider page").expect("slider page");
        let snap = runtime.presentation_of(window).expect("slider snap");
        let vol_id = snap
            .find_label("Master Volume")
            .expect("master volume thumb")
            .id();
        runtime
            .keydown_node(vol_id, Key::ArrowRight)
            .expect("step volume up");
        let snap = runtime.presentation_of(window).expect("slider snap after");
        assert_eq!(
            snap.find_label("Master Volume")
                .expect("master volume thumb")
                .text_value(),
            Some("61")
        );
        assert!(
            Scene::build_with(&snap, viewport, &light_env, &InteractionPaths::default())
                .expect("slider light scene")
                .elements()
                .len()
                > 15
        );

        // 7. 真 RTL + Dark 切换：点击顶栏 Toggle direction 与 Toggle theme，验证根节点 dir="rtl"
        //    与滑块水平方向键 RTL 镜像（ArrowRight 在 RTL 下递减 61 -> 60）。
        runtime
            .click_label("Toggle direction")
            .expect("toggle direction to rtl");
        runtime
            .click_label("Toggle theme")
            .expect("toggle theme to dark");
        let rtl_snap = runtime
            .presentation_of(window)
            .expect("slider dark rtl snap");
        let root_dir = rtl_snap
            .roots()
            .first()
            .and_then(|n| n.as_element())
            .and_then(|el| el.attr("dir"))
            .and_then(SnapshotAttr::as_text);
        assert_eq!(
            root_dir,
            Some("rtl"),
            "toggling direction in GalleryApp must publish dir=rtl on root"
        );
        let vol_rtl_id = rtl_snap
            .find_label("Master Volume")
            .expect("master volume thumb rtl")
            .id();
        runtime
            .keydown_node(vol_rtl_id, Key::ArrowRight)
            .expect("step volume down in rtl");
        let rtl_after = runtime
            .presentation_of(window)
            .expect("slider rtl snap after");
        assert_eq!(
            rtl_after
                .find_label("Master Volume")
                .expect("master volume thumb rtl after")
                .text_value(),
            Some("60"),
            "ArrowRight in RTL gallery Slider must decrement Master Volume"
        );
        assert!(
            Scene::build_with(
                &rtl_after,
                viewport,
                &dark_rtl_env,
                &InteractionPaths::default()
            )
            .expect("slider real dark rtl scene")
            .elements()
            .len()
                > 15
        );
    }
}
