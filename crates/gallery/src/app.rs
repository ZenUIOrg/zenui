//! 可见 gallery：页面导航、主题切换与全部页面组件。

use zenui::prelude::*;
use zenui::ui::{ScrollView, ScrollViewOptions, ScrollViewScrollbar};

use crate::pages::{
    ActionsPage, CommandsPage, DataPageHost, DisplayPage, FeedbackPage, FormsPage,
    HighContrastPage, NavigationPage, OverlaysPage, Page, PanelsPage, RtlPage, StatesPage,
    TextScalePage, ThemesPage,
};

/// 可见 gallery 的窗口目录键。
pub const GALLERY_WINDOW: &str = "gallery";

/// 声明并显示 gallery 窗口；宿主随后把它呈现为真实窗口。
///
/// # Errors
///
/// 目录声明失败或 primary 窗口无法打开时返回 [`WindowError`]。
pub fn open_gallery_window(runtime: &mut Runtime) -> Result<WindowCtx, WindowError> {
    // 数据页的 Store 在结构 staging 之外准备；页面挂载时只读。
    crate::pages::prepare_demo_store();
    runtime.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new(GALLERY_WINDOW)
                .primary()
                .titled("ZenUI Gallery")
                .sized(1120, 780),
            |window| {
                view! { <GalleryApp window={window} /> }
            },
        )?;
        Ok(())
    })?;
    runtime.show(GALLERY_WINDOW)
}

/// 带侧栏导航与主题切换的 gallery 外壳。
#[component]
pub fn GalleryApp(window: WindowCtx) -> MountResult<MountPlan> {
    let page = signal(Page::Actions);
    let dark = signal(
        window
            .appearance()
            .is_ok_and(|value| value == Appearance::Dark),
    );
    let toggle_theme = move || {
        let next = !dark.get();
        dark.set(next);
        let _ = window.set_appearance(if next {
            Appearance::Dark
        } else {
            Appearance::Light
        });
    };
    view! {
        <view class="flex flex-row gap-4 p-4 bg-surface">
            <view class="flex flex-col gap-2" style:width={once(px(176.0))}>
                <text class="text-lg font-bold">"ZenUI Gallery"</text>
                <text class="text-xs text-muted">"Validation pages"</text>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Actions page"
                    pressed={memo(move || page.get() == Page::Actions)}
                    on:click={move || page.set(Page::Actions)}
                >"Actions"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Forms page"
                    pressed={memo(move || page.get() == Page::Forms)}
                    on:click={move || page.set(Page::Forms)}
                >"Forms"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Overlays page"
                    pressed={memo(move || page.get() == Page::Overlays)}
                    on:click={move || page.set(Page::Overlays)}
                >"Overlays"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Panels page"
                    pressed={memo(move || page.get() == Page::Panels)}
                    on:click={move || page.set(Page::Panels)}
                >"Panels"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Navigation page"
                    pressed={memo(move || page.get() == Page::Navigation)}
                    on:click={move || page.set(Page::Navigation)}
                >"Navigation"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Feedback page"
                    pressed={memo(move || page.get() == Page::Feedback)}
                    on:click={move || page.set(Page::Feedback)}
                >"Feedback"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Display page"
                    pressed={memo(move || page.get() == Page::Display)}
                    on:click={move || page.set(Page::Display)}
                >"Display"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Data page"
                    pressed={memo(move || page.get() == Page::Data)}
                    on:click={move || page.set(Page::Data)}
                >"Data"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="States page"
                    pressed={memo(move || page.get() == Page::States)}
                    on:click={move || page.set(Page::States)}
                >"States"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Themes page"
                    pressed={memo(move || page.get() == Page::Themes)}
                    on:click={move || page.set(Page::Themes)}
                >"Themes"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="RTL page"
                    pressed={memo(move || page.get() == Page::Rtl)}
                    on:click={move || page.set(Page::Rtl)}
                >"RTL"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Text scale page"
                    pressed={memo(move || page.get() == Page::TextScale)}
                    on:click={move || page.set(Page::TextScale)}
                >"Text scale"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="High contrast page"
                    pressed={memo(move || page.get() == Page::HighContrast)}
                    on:click={move || page.set(Page::HighContrast)}
                >"High contrast"</button>
                <button
                    class="w-full text-start px-3 py-2 rounded-md bg-control aria-pressed:bg-accent aria-pressed:text-inverse"
                    label="Commands page"
                    pressed={memo(move || page.get() == Page::Commands)}
                    on:click={move || page.set(Page::Commands)}
                >"Commands"</button>
            </view>
            <view class="flex flex-col gap-3" style:width={once(px(872.0))}>
                <view class="flex flex-row justify-between items-center">
                    <text class="text-sm text-muted">{move || page.get().title().to_owned()}</text>
                    <button
                        class="bg-control rounded-md px-3 py-1"
                        label="Toggle theme"
                        on:click={move || toggle_theme()}
                    >"Toggle theme"</button>
                </view>
                <ScrollView
                    label="Page content"
                    options={ScrollViewOptions::default()
                        .height(px(648.0))
                        .scrollbar(ScrollViewScrollbar::Auto)}
                >
                    <PageBody page={page} />
                </ScrollView>
            </view>
        </view>
    }
}

#[component]
fn PageBody(page: Signal<Page>) -> MountResult<MountPlan> {
    let actions = memo(move || page.get() == Page::Actions);
    let forms = memo(move || page.get() == Page::Forms);
    let overlays = memo(move || page.get() == Page::Overlays);
    let panels = memo(move || page.get() == Page::Panels);
    let navigation = memo(move || page.get() == Page::Navigation);
    let feedback = memo(move || page.get() == Page::Feedback);
    let display = memo(move || page.get() == Page::Display);
    let data = memo(move || page.get() == Page::Data);
    let states = memo(move || page.get() == Page::States);
    let themes = memo(move || page.get() == Page::Themes);
    let rtl = memo(move || page.get() == Page::Rtl);
    let text_scale = memo(move || page.get() == Page::TextScale);
    let commands = memo(move || page.get() == Page::Commands);
    view! {

        <Show when={actions} fallback={move || view! {
            <Show when={forms} fallback={move || view! {
                <Show when={overlays} fallback={move || view! {
                    <Show when={panels} fallback={move || view! {
                    <Show when={navigation} fallback={move || view! {
                        <Show when={feedback} fallback={move || view! {
                            <Show when={display} fallback={move || view! {
                                <Show when={data} fallback={move || view! {
                                    <Show when={states} fallback={move || view! {
                                        <Show when={themes} fallback={move || view! {
                                            <Show when={rtl} fallback={move || view! {
                                                <Show when={text_scale} fallback={move || view! {
                                                    <Show when={commands} fallback={move || view! {
                                                        <HighContrastPage />
                                                    }}>
                                                        <CommandsPage />
                                                    </Show>
                                                }}>
                                                    <TextScalePage />
                                                </Show>
                                            }}>
                                                <RtlPage />
                                            </Show>
                                        }}>
                                            <ThemesPage />
                                        </Show>
                                    }}>
                                        <StatesPage />
                                    </Show>
                                }}>
                                    <DataPageHost />
                                </Show>
                            }}>
                                <DisplayPage />
                            </Show>
                        }}>
                            <FeedbackPage />
                        </Show>
                        }}>
                            <NavigationPage />
                        </Show>
                    }}>
                        <PanelsPage />
                    </Show>
                }}>
                    <OverlaysPage />
                </Show>
            }}>
                <FormsPage />
            </Show>
        }}>
            <ActionsPage />
        </Show>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_switches_pages_and_toggles_the_published_appearance() {
        let mut runtime = Runtime::new();
        let window = open_gallery_window(&mut runtime).expect("open the gallery");
        let snapshot = runtime.presentation_of(window).expect("initial snapshot");
        assert!(
            snapshot.find_label("Primary action").is_some(),
            "the actions page is the initial page"
        );

        runtime.click_label("Forms page").expect("switch to forms");
        let snapshot = runtime.presentation_of(window).expect("forms snapshot");
        assert!(
            snapshot.find_label("Email").is_some(),
            "the forms page replaced the actions page"
        );

        runtime
            .click_label("Toggle theme")
            .expect("toggle the appearance");
        let snapshot = runtime.presentation_of(window).expect("dark snapshot");
        assert_eq!(snapshot.appearance(), Appearance::Dark);
        assert!(
            snapshot.find_label("Email").is_some(),
            "theme changes do not remount the page"
        );

        runtime
            .click_label("Overlays page")
            .expect("switch to overlays");
        let snapshot = runtime.presentation_of(window).expect("overlays snapshot");
        assert!(
            snapshot.find_label("Cancel rename").is_some(),
            "the dialog starts open"
        );
        runtime
            .click_label("Cancel rename")
            .expect("dismiss the modal dialog");
        assert!(
            runtime
                .texts()
                .iter()
                .any(|text| text.contains("dialog cancelled")),
            "the modal dialog's own buttons can close it"
        );
        runtime
            .click_label("Show help")
            .expect("the page is interactive again after the dialog closes");

        runtime
            .click_label("Commands page")
            .expect("switch to commands");
        let snapshot = runtime.presentation_of(window).expect("commands snapshot");
        assert!(
            snapshot.find_label("Command palette").is_some(),
            "the command palette page replaces the overlays page"
        );
    }
}
