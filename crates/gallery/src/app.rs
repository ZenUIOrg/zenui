//! 可见 gallery 外壳：文档站式侧栏、全局外观切换与当前页面内容区。

use zenui::prelude::*;

use crate::pages::{IconsPage, Page};

/// 可见 gallery 的窗口目录键。
pub const GALLERY_WINDOW: &str = "gallery";

/// 声明并显示 gallery 主窗口；宿主随后把它呈现为真实 GPU 窗口。
///
/// # Errors
///
/// 目录声明失败或 primary 窗口无法打开时返回 [`WindowError`]。
pub fn open_gallery_window(runtime: &mut Runtime) -> Result<WindowCtx, WindowError> {
    runtime.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new(GALLERY_WINDOW)
                .primary()
                .titled("ZenUI Gallery")
                .sized(1240, 820),
            |window| {
                view! { <GalleryApp window={window} /> }
            },
        )?;
        Ok(())
    })?;
    runtime.show(GALLERY_WINDOW)
}

/// 文档站式可见 gallery 外壳：左侧导航、顶栏全局开关与页面主体。
#[component]
pub fn GalleryApp(window: WindowCtx) -> MountResult<MountPlan> {
    let page = signal(Page::Icons);
    let dark = memo(move || {
        window
            .appearance()
            .is_ok_and(|value| value == Appearance::Dark)
    });
    let toggle_theme = move || {
        let next = !dark.get();
        let _ = window.set_appearance(if next {
            Appearance::Dark
        } else {
            Appearance::Light
        });
    };

    view! {
        <view class="w-full h-screen flex flex-row bg-white dark:bg-zinc-950 text-zinc-950 dark:text-zinc-50 overflow-hidden">
            <view
                aria:label="Gallery navigation"
                class="w-[220px] shrink-0 h-full flex flex-col gap-5 p-4 border-e border-zinc-200 dark:border-zinc-800 bg-zinc-50 dark:bg-zinc-900"
            >
                <view class="flex flex-row items-center gap-2.5 px-1 bg-transparent">
                    <view class="size-7 rounded-md bg-zinc-900 dark:bg-zinc-100 text-white dark:text-zinc-950 flex items-center justify-center shrink-0">
                        <icon name="layout-dashboard" class="size-4 stroke-2" />
                    </view>
                    <view class="flex flex-col bg-transparent">
                        <text class="text-sm font-semibold text-zinc-950 dark:text-zinc-50">"ZenUI Gallery"</text>
                        <text class="text-[11px] text-zinc-500 dark:text-zinc-400">"Visible Workbench"</text>
                    </view>
                </view>

                <view class="flex flex-col gap-1 bg-transparent">
                    <text class="px-2 py-1 text-[11px] font-semibold text-zinc-500 dark:text-zinc-400">"Foundations"</text>
                    <button
                        aria:label="Icons page"
                        class="w-full justify-start gap-2 px-2.5 py-2 rounded-md border-0 bg-transparent text-sm font-medium text-zinc-700 dark:text-zinc-300 hover:bg-zinc-200 dark:hover:bg-zinc-800 aria-pressed:bg-zinc-900 aria-pressed:text-white dark:aria-pressed:bg-zinc-100 dark:aria-pressed:text-zinc-950 cursor-pointer"
                        aria:pressed={memo(move || page.get() == Page::Icons)}
                        on:click={move || page.set(Page::Icons)}
                    >
                        <icon name="star" class="size-4 stroke-2" />
                        <text>"Icons"</text>
                    </button>
                </view>
            </view>

            <view class="flex-1 flex flex-col min-w-0 min-h-0 bg-transparent">
                <view class="h-14 shrink-0 px-6 border-b border-zinc-200 dark:border-zinc-800 flex flex-row items-center justify-between bg-white dark:bg-zinc-950">
                    <view class="flex flex-col bg-transparent">
                        <text class="text-base font-semibold text-zinc-950 dark:text-zinc-50">{move || page.get().title().to_owned()}</text>
                        <text class="text-xs text-zinc-500 dark:text-zinc-400">{move || page.get().subtitle().to_owned()}</text>
                    </view>
                    <button
                        aria:label="Toggle theme"
                        class="flex flex-row items-center gap-2 px-3 py-1.5 rounded-md border border-zinc-200 dark:border-zinc-800 bg-white dark:bg-zinc-900 text-xs font-medium text-zinc-800 dark:text-zinc-200 hover:bg-zinc-100 dark:hover:bg-zinc-800 cursor-pointer"
                        on:click={move || toggle_theme()}
                    >
                        <Show
                            when={dark}
                            fallback={move || view! {
                                <icon name="moon" class="size-4 stroke-2" />
                            }}
                        >
                            <icon name="sun" class="size-4 stroke-2" />
                        </Show>
                        <text>{move || if dark.get() { "Light Mode".to_owned() } else { "Dark Mode".to_owned() }}</text>
                    </button>
                </view>

                <view class="flex-1 min-h-0 p-5 overflow-hidden bg-transparent">
                    <IconsPage />
                </view>
            </view>
        </view>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_render::{InteractionPaths, Scene, SceneEnv, Viewport};

    #[test]
    fn icons_gallery_filters_selects_and_toggles_dark_mode() {
        let mut runtime = Runtime::new();
        let window = open_gallery_window(&mut runtime).expect("open gallery window");
        let snapshot = runtime.presentation_of(window).expect("initial snapshot");

        assert!(snapshot.find_label("chevron-right").is_some());
        assert!(snapshot.find_label("triangle-alert").is_some());
        assert!(snapshot.find_label("Select custom app-mark icon").is_some());
        assert!(
            runtime.texts().iter().any(|text| text == "Dark Mode"),
            "initial light appearance shows Dark Mode toggle label"
        );

        // 先对未筛选的完整初始快照构建场景，确认全部 113 个内建与自定义图标均可解析。
        for &icon in zenui_render::BuiltinIcon::ALL {
            assert!(
                snapshot.find_label(icon.name()).is_some(),
                "unfiltered gallery snapshot mounts card for `{}`",
                icon.name()
            );
        }
        let env = SceneEnv::default().with_icons(crate::gallery_icons());
        let viewport = Viewport::new(1240.0, 820.0, 1.0).expect("viewport");
        let full_scene = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
            .expect("full unfiltered gallery scene builds cleanly");
        let icon_elements = full_scene
            .elements()
            .iter()
            .filter(|element| element.visual() == zenui_render::Visual::Icon)
            .count();
        assert!(
            icon_elements > zenui_render::BuiltinIcon::ALL.len(),
            "full scene renders at least all {} builtins + custom mark, got {icon_elements}",
            zenui_render::BuiltinIcon::ALL.len()
        );

        // 切换到 shadcn Core 筛选，过滤掉非核心图标。
        runtime
            .click_label("Filter shadcn core icons")
            .expect("filter shadcn core");
        let filtered = runtime.presentation_of(window).expect("filtered snapshot");
        assert!(filtered.find_label("triangle-alert").is_some());
        assert!(filtered.find_label("car").is_none());

        // 点击图标卡片与尺寸按钮更新检查器，再切换深色模式验证响应式外观标签与深色场景。
        runtime
            .click_label("triangle-alert")
            .expect("select triangle-alert");
        runtime.click_label("Size 32px").expect("select 32px");
        runtime.click_label("Toggle theme").expect("toggle dark");
        let dark_snap = runtime.presentation_of(window).expect("dark snapshot");
        assert_eq!(dark_snap.appearance(), Appearance::Dark);
        assert!(
            runtime.texts().iter().any(|text| text == "Light Mode"),
            "dark appearance updates the reactive theme toggle label"
        );
        assert!(
            runtime
                .texts()
                .iter()
                .any(|text| text.contains("triangle-alert") && text.contains("size-8")),
            "inspector snippet updates to the clicked icon and active size"
        );

        let dark_scene =
            Scene::build_with(&dark_snap, viewport, &env, &InteractionPaths::default())
                .expect("dark filtered gallery scene builds cleanly");
        assert!(dark_scene.elements().len() > 20);
    }
}
