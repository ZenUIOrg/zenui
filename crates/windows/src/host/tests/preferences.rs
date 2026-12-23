//! 系统偏好、高对比度、文本缩放、主题派生调色板与环境代际。

use crate::host::preferences::{direction_from_language_id, theme_for};
use zenui_render::{Direction, RenderPalette};
use zenui_style::theme::Theme;

use super::support::*;
use super::*;

#[test]
fn sampling_system_preferences_returns_a_valid_scale() {
    let preferences = sample_system_preferences();
    assert!(
        (100..=225).contains(&preferences.text_scale_percent()),
        "the sampled scale is always in the supported range"
    );
}

#[test]
fn rtl_languages_select_the_rtl_direction_from_the_language_id() {
    // 主语言 ID：阿拉伯语（沙特）、希伯来语、波斯语、乌尔都语。
    for language in [0x0401, 0x040D, 0x0429, 0x0420] {
        assert_eq!(
            direction_from_language_id(language),
            Direction::Rtl,
            "language id {language:#06x} is written right-to-left"
        );
    }
    // 英语（美国）、中文（中国）、日语。
    for language in [0x0409, 0x0804, 0x0411] {
        assert_eq!(
            direction_from_language_id(language),
            Direction::Ltr,
            "language id {language:#06x} is written left-to-right"
        );
    }
    assert_eq!(direction_from_language_id(0), Direction::Ltr);
}

fn tall_direction_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(300, 200), |_| {
                view! {
                    <view class="flex-row w-full">
                        <view
                            aria:label="first"
                            style:width={once(px(40.0))}
                            style:height={once(px(10.0))}
                        />
                        <view style:height={once(px(800.0))} />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the direction window");
    Host::open(runtime, HostConfig::hidden().with_direction(Direction::Rtl))
        .expect("open the direction host")
}

#[test]
fn an_injected_direction_reaches_the_scene_and_moves_the_scrollbar() {
    let mut host = tall_direction_host();
    assert_eq!(host.direction(), Direction::Rtl);
    host.render().expect("render RTL");
    let scene = host.scene(MAIN).expect("scene");
    assert_eq!(scene.direction(), Direction::Rtl);
    assert_eq!(
        scene.scrollbar().expect("overflow").track().x,
        4.0,
        "RTL puts the scrollbar on the left"
    );
    let first = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("first")
        .expect("first")
        .id();
    assert_eq!(
        scene.node(first).expect("first geometry").rect().right(),
        300.0,
        "the first row child sits at the right edge"
    );

    let env_generation = host.windows.get(MAIN).expect("window").env_generation;
    host.set_direction(Direction::Ltr);
    assert_eq!(host.direction(), Direction::Ltr);
    assert!(
        host.windows.get(MAIN).expect("window").env_generation > env_generation,
        "a direction change advances the environment generation"
    );
    host.render().expect("render LTR");
    let scene = host.scene(MAIN).expect("scene");
    assert_eq!(scene.direction(), Direction::Ltr);
    assert_eq!(
        scene.scrollbar().expect("overflow").track().x,
        288.0,
        "LTR puts the scrollbar on the right"
    );
}

#[test]
fn high_contrast_overrides_the_application_appearance() {
    let colors = HighContrastColors {
        window: [1, 2, 3, 255],
        window_text: [4, 5, 6, 255],
        button_face: [7, 8, 9, 255],
        button_highlight: [10, 11, 12, 255],
        button_shadow: [13, 14, 15, 255],
        gray_text: [16, 17, 18, 255],
        highlight: [19, 20, 21, 255],
        highlight_text: [22, 23, 24, 255],
        window_frame: [25, 26, 27, 255],
    };
    assert_eq!(
        RenderPalette::from_theme(&theme_for(
            Appearance::Dark,
            SystemPreferences::new(true, 100),
            || colors
        ))
        .expect("built-in themes cover every color token"),
        RenderPalette::from_theme(&Theme::high_contrast(colors))
            .expect("the built-in high-contrast theme is complete"),
        "high contrast overrides the dark appearance"
    );
    assert_eq!(
        RenderPalette::from_theme(&theme_for(
            Appearance::Dark,
            SystemPreferences::new(false, 100),
            || { unreachable!("normal appearance does not sample system colors") }
        ))
        .expect("built-in themes cover every color token"),
        RenderPalette::from_theme(&Theme::dark()).expect("the built-in dark theme is complete")
    );
    assert_eq!(
        RenderPalette::from_theme(&theme_for(
            Appearance::Light,
            SystemPreferences::new(false, 100),
            || { unreachable!("normal appearance does not sample system colors") }
        ))
        .expect("built-in themes cover every color token"),
        RenderPalette::from_theme(&Theme::light()).expect("the built-in light theme is complete")
    );
}

#[test]
fn the_host_selects_a_theme_alongside_the_palette() {
    use zenui_style::theme::ThemeMode;
    use zenui_style::token::ColorToken;

    let colors = HighContrastColors {
        window: [1, 2, 3, 255],
        window_text: [4, 5, 6, 255],
        button_face: [7, 8, 9, 255],
        button_highlight: [10, 11, 12, 255],
        button_shadow: [13, 14, 15, 255],
        gray_text: [16, 17, 18, 255],
        highlight: [19, 20, 21, 255],
        highlight_text: [22, 23, 24, 255],
        window_frame: [25, 26, 27, 255],
    };
    let high_contrast = theme_for(Appearance::Dark, SystemPreferences::new(true, 100), || {
        colors
    });
    assert_eq!(high_contrast.mode(), ThemeMode::HighContrast);
    assert_eq!(
        high_contrast.color(ColorToken::Primary),
        Ok(colors.highlight),
        "the high-contrast theme uses the sampled system colors"
    );
    assert_eq!(
        theme_for(Appearance::Dark, SystemPreferences::new(false, 100), || {
            unreachable!("normal appearance does not sample system colors")
        })
        .mode(),
        ThemeMode::Dark
    );
    assert_eq!(
        theme_for(
            Appearance::Light,
            SystemPreferences::new(false, 100),
            || { unreachable!("normal appearance does not sample system colors") }
        )
        .mode(),
        ThemeMode::Light
    );
}

#[test]
fn system_preferences_fall_back_to_100_percent_outside_the_supported_range() {
    assert_eq!(
        SystemPreferences::new(true, 99),
        SystemPreferences::new(true, 100),
        "below the range falls back to 100%"
    );
    assert_eq!(
        SystemPreferences::new(true, 226),
        SystemPreferences::new(true, 100),
        "above the range falls back to 100%"
    );
    let preferences = SystemPreferences::new(true, 225);
    assert!(preferences.high_contrast());
    assert_eq!(preferences.text_scale_percent(), 225);
    assert_eq!(
        SystemPreferences::default(),
        SystemPreferences::new(false, 100)
    );
}

#[test]
fn injected_system_preferences_repaint_without_a_model_transaction() {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    let mut host = Host::open(
        runtime,
        HostConfig::hidden().with_system_preferences(SystemPreferences::new(true, 150)),
    )
    .expect("open host");
    assert_eq!(
        host.system_preferences(),
        SystemPreferences::new(true, 150),
        "the injected startup value replaces sampling"
    );
    host.windows.get_mut(MAIN).expect("window").paint_requested = false;
    let revision = host.runtime.presentation_revision();
    host.set_system_preferences(SystemPreferences::new(false, 225));
    assert_eq!(
        host.system_preferences(),
        SystemPreferences::new(false, 225)
    );
    assert!(
        host.windows.get(MAIN).expect("window").paint_requested,
        "a preference change requests a repaint"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "preferences do not enter the presentation snapshot"
    );
}

#[test]
fn a_settings_broadcast_resamples_and_repaints_only_on_change() {
    let mut host = open_host();
    let current = host.system_preferences();
    host.windows.get_mut(MAIN).expect("window").paint_requested = false;
    host.settings_sample = Some(current);
    host.with_window(MAIN, |host, window| {
        host.handle_window_message(window, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0))
    })
    .expect("unchanged settings");
    assert!(
        !host.windows.get(MAIN).expect("window").paint_requested,
        "an unchanged sample does not request a repaint"
    );

    host.settings_sample = Some(SystemPreferences::new(true, 200));
    let revision = host.runtime.presentation_revision();
    host.with_window(MAIN, |host, window| {
        host.handle_window_message(window, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0))
    })
    .expect("changed settings");
    assert_eq!(host.system_preferences(), SystemPreferences::new(true, 200));
    assert!(
        host.windows.get(MAIN).expect("window").paint_requested,
        "a changed sample requests a repaint"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "a settings change does not touch the presentation snapshot"
    );
}

#[test]
fn a_settings_broadcast_applies_a_new_text_scale() {
    let mut host = open_host();
    let env_generation = host.windows.get(MAIN).expect("window").env_generation;
    host.settings_sample = Some(SystemPreferences::new(false, 225));
    host.with_window(MAIN, |host, window| {
        host.handle_window_message(window, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0))
    })
    .expect("settings change");
    assert_eq!(
        host.system_preferences().text_scale_percent(),
        225,
        "the broadcast samples the injected scale"
    );
    assert!(
        host.windows.get(MAIN).expect("window").paint_requested,
        "the broadcast requests a repaint"
    );
    assert!(
        host.windows.get(MAIN).expect("window").env_generation > env_generation,
        "the receiving window advances its environment generation"
    );
    host.render().expect("render at the new scale");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    assert!(
        (host
            .scene(MAIN)
            .expect("scene")
            .node(node)
            .expect("draft geometry")
            .resolved_style()
            .font_size()
            - 36.0)
            .abs()
            < 0.01,
        "the render uses the sampled scale"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .cache_key()
            .env_generation(),
        host.windows.get(MAIN).expect("window").env_generation,
        "the rebuilt scene carries the broadcast generation"
    );
}

#[test]
fn a_text_scale_change_rebuilds_text_and_preserves_edit_state() {
    let mut host = open_host();
    host.runtime
        .focus("What needs to be done?")
        .expect("focus the draft");
    host.runtime
        .input("What needs to be done?", "Scaled draft")
        .expect("type the draft");
    host.render().expect("render at 100%");
    let snapshot = host.runtime.presentation().expect("snapshot");
    let node = snapshot
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    host.runtime
        .set_caret_node(node, 3)
        .expect("place the caret");
    host.render().expect("render the caret");
    let (base_size, base_height, base_caret) = {
        let scene = host.scene(MAIN).expect("base scene");
        let base = scene.node(node).expect("base draft");
        (
            base.resolved_style().font_size(),
            base.rect().height,
            scene.caret(node).expect("base caret"),
        )
    };
    let revision = host.runtime.presentation_revision();
    let env_generation = host.windows.get(MAIN).expect("window").env_generation;
    let tree = host.accessibility_tree(MAIN).expect("tree");
    let base_bounds = tree.logical_rect(tree.node(node).expect("draft node"));

    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    let scene = host.scene(MAIN).expect("scaled scene");
    let scaled = scene.node(node).expect("scaled draft");
    assert!((base_size - 16.0).abs() < 0.01);
    assert!(
        (scaled.resolved_style().font_size() - 36.0).abs() < 0.01,
        "225% scales the draft text"
    );
    assert!(scaled.rect().height > base_height);
    let caret = scene.caret(node).expect("scaled caret");
    assert!(caret.height > base_caret.height);
    assert_eq!(
        host.runtime.presentation().expect("snapshot").focus(),
        Some(node),
        "focus survives the rebuild"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "text scale does not enter the presentation snapshot"
    );
    assert!(
        host.windows.get(MAIN).expect("window").env_generation > env_generation,
        "text scale advances the environment generation"
    );
    let tree = host.accessibility_tree(MAIN).expect("tree");
    let scaled_bounds = tree.logical_rect(tree.node(node).expect("draft node"));
    assert!(
        scaled_bounds.height > base_bounds.height,
        "accessibility bounds follow the scaled layout"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .cache_key()
            .env_generation(),
        host.windows.get(MAIN).expect("window").env_generation
    );
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .node(node)
            .and_then(|element| element.text_value()),
        Some("Scaled draft"),
        "the local edit value survives without on:input"
    );
}

#[test]
fn a_text_scale_repaint_keeps_the_mounted_row_window() {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..40 {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
    }
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open a tall host");
    host.render().expect("render at 100%");

    let mounted_before: Vec<RowId> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| item.row)
        .collect();
    assert!(mounted_before.len() < 40, "the list is windowed");
    let last = mounted_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    host.runtime.focus(&label).expect("focus the row editor");
    host.runtime
        .set_caret_node(node, 0)
        .expect("place the caret");
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.render().expect("render the local edit");

    let revision = host.runtime.presentation_revision();
    let row_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");

    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "text scale must not resync the row window"
    );
    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| item.row)
            .collect::<Vec<_>>(),
        mounted_before,
        "the mounted rows and their local state survive the scale change"
    );
    let scene = host.scene(MAIN).expect("scaled scene");
    assert!(
        scene.row_bands()[0].row_height() > row_height,
        "the scene really adopted the scaled row height"
    );
    assert_eq!(
        scene.row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );
    assert_eq!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .find_label(&label)
            .expect("the edited row remains mounted")
            .text_value(),
        Some("local "),
        "the local edit survives the preference repaint"
    );
}

/// 未 seed 的 40 行 todo 宿主；行标题是 `Task 0..rows`。
fn windowed_todo_host(rows: usize) -> Host {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..rows {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
    }
    Host::open(runtime, HostConfig::hidden()).expect("open a tall host")
}

/// 已挂载的窗口化行编辑器，按快照先序（即行窗口顺序）返回。
fn mounted_row_editors(host: &Host) -> Vec<NodeId> {
    host.runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .filter(|element| {
            element
                .label()
                .is_some_and(|label| label.starts_with("Edit Task "))
        })
        .map(|element| element.id())
        .collect()
}

#[test]
fn a_posted_key_after_a_text_scale_repaint_keeps_the_mounted_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let rows_before: Vec<RowId> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| item.row)
        .collect();
    let owners_before: Vec<(RowId, u64, u32)> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| (item.row, item.instance, item.owner))
        .collect();
    let editors_before = mounted_row_editors(&host);
    assert!(rows_before.len() < 40, "the list is windowed");
    assert_eq!(
        editors_before.len(),
        rows_before.len(),
        "every mounted row has an editor"
    );
    assert_eq!(
        host.scene(MAIN).expect("scene").row_bands()[0].first_row(),
        0
    );

    // 焦点留在第一行内（缩放后仍在视口顶部），这样 Tab 不会触发显露
    // 滚动；本地编辑落在最后一行，缩放后的短窗口不再覆盖它。
    let first = 0;
    let focus_label = format!("Edit Task {first}");
    let focus_node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&focus_label)
        .expect("the first mounted editor")
        .id();
    host.runtime
        .focus(&focus_label)
        .expect("focus the row editor");
    let last = rows_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.runtime
        .set_selection_node(node, 2, 5)
        .expect("select inside the local edit");
    host.render().expect("render the local edit");
    let (caret_before, selection_before) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let edit = snapshot
            .find_label(&label)
            .expect("editor")
            .edit()
            .expect("edit state");
        (edit.caret(), edit.selection())
    };
    assert_eq!(selection_before, Some((2, 5)));

    // 225% 重绘：场景换行高，但已挂载行窗口不变。
    let revision = host.runtime.presentation_revision();
    let row_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "text scale must not resync the row window"
    );
    let scaled_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    assert!(
        scaled_height > row_height,
        "the repaint adopts the scaled row height"
    );
    assert_eq!(
        host.scene(MAIN).expect("scene").row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );

    // 真实投递的键盘消息（不是只重绘）也必须保持同一挂载窗口。
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：消息目标是宿主持有的 HWND；pump 在返回后结算。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_TAB.0 as usize), LPARAM(0)) }
        .expect("post a Tab key");
    host.pump().expect("pump the posted key");
    assert!(
        host.windows.get(MAIN).expect("window").keyboard_modality,
        "the posted key reached the host"
    );
    assert_ne!(
        host.runtime.presentation().expect("snapshot").focus(),
        Some(focus_node),
        "Tab moved focus and changed the snapshot"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene after the key")
            .scroll_offset(),
        0,
        "the key did not scroll; the window stays mounted on its own"
    );

    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| (item.row, item.instance, item.owner))
            .collect::<Vec<_>>(),
        owners_before,
        "mounted rows keep their RowId, instance and owner"
    );
    assert_eq!(
        mounted_row_editors(&host),
        editors_before,
        "mounted editors keep their Node IDs"
    );
    let scene = host.scene(MAIN).expect("scene after the key");
    assert!(
        (scene.row_bands()[0].row_height() - scaled_height).abs() < 0.01,
        "the key scene keeps the scaled row height"
    );
    assert_eq!(
        scene.row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label(&label)
        .expect("the edited row remains mounted");
    assert_eq!(
        element.text_value(),
        Some("local "),
        "the local edit survives the key input"
    );
    let edit = element.edit().expect("edit state");
    assert_eq!(
        edit.caret(),
        caret_before,
        "the caret survives the key input"
    );
    assert_eq!(
        edit.selection(),
        selection_before,
        "the selection survives the key input"
    );
}

#[test]
fn a_scroll_and_a_resize_after_a_text_scale_change_resync_the_row_window() {
    let mut host = windowed_todo_host(40);
    // 先收窄到 440px 视口再放大回 700px（增长 260px >= 2 行），既足够一页 PageDown 越过 225% 头部，
    // 又避免在 768px 高度 CI 虚拟显示器上被桌面最大高度夹取。
    host.resize(MAIN, 900, 440).expect("start compact");
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the repaint keeps the committed window"
    );
    let scaled_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();

    // PageDown 是真实滚动：清除 defer，并按缩放后的行高重算窗口（440px 视口下翻两页越过 225% 头部）。
    for _ in 0..2 {
        send_msg(
            &mut host,
            MSG {
                message: WM_KEYDOWN,
                wParam: WPARAM(VK_NEXT.0 as usize),
                ..Default::default()
            },
        );
    }
    let band = *host
        .scene(MAIN)
        .expect("scrolled scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert!(
        band.first_row() > 0,
        "the scroll resynced the mounted window"
    );
    assert_eq!(band.total_rows(), 40);
    assert!(
        (band.row_height() - scaled_height).abs() < 0.01,
        "the resync keeps the scaled row height"
    );
    let scrolled = host.runtime.for_items().len();
    assert!(scrolled < 40, "the resynced window stays bounded");

    // 尺寸变化同样重新参与同步：更高的视口挂载更多行。
    host.resize(MAIN, 900, 700).expect("resize the window");
    host.render().expect("render the resized frame");
    let band = *host
        .scene(MAIN)
        .expect("resized scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(band.total_rows(), 40);
    assert!(
        (band.row_height() - scaled_height).abs() < 0.01,
        "the resize keeps the scaled row height"
    );
    assert!(
        host.runtime.for_items().len() > scrolled,
        "the resize mounts the rows the taller viewport needs"
    );
}

#[test]
fn a_row_insertion_after_a_text_scale_change_resyncs_the_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the repaint keeps the committed window"
    );

    // 结构变化（新增行）改变行带总数，是允许重算窗口的第三种输入。
    host.runtime
        .input("What needs to be done?", "Task 40")
        .expect("fill the draft");
    host.runtime.submit("Add task").expect("add a row");
    host.render().expect("render the structural change");
    let band = *host
        .scene(MAIN)
        .expect("resynced scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(band.total_rows(), 41, "the band reports the new row count");
    assert_eq!(band.first_row(), 0);
    assert!(
        host.runtime.for_items().len() < mounted_at_100,
        "the structural change resyncs to the scaled window"
    );
}

#[test]
fn a_resize_after_a_text_scale_change_resyncs_without_a_prior_scroll() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    let height_at_100 = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    assert!(mounted_at_100 < 40, "the list is windowed");

    // 225% 再回到 100%：两次偏好重绘都保持已挂载窗口。
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the 225% repaint keeps the committed window"
    );
    host.set_system_preferences(SystemPreferences::new(false, 100));
    host.render().expect("render back at 100%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the 100% repaint keeps the committed window"
    );

    // 没有滚动：公开 resize 路径自己必须结束偏好 defer。SetWindowPos 在
    // `without_routing` 里执行，WM_SIZE 不会到达 `note_window_geometry_changed`。
    host.resize(MAIN, 900, 1400)
        .expect("resize the window taller");
    let band = *host
        .scene(MAIN)
        .expect("resized scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(
        band.total_rows(),
        40,
        "the band still describes the full list"
    );
    assert_eq!(band.first_row(), 0, "the resize did not scroll");
    assert!(
        (band.row_height() - height_at_100).abs() < 0.01,
        "the resize keeps the current row height"
    );
    assert!(
        host.runtime.for_items().len() > mounted_at_100,
        "the taller viewport mounts the rows it needs"
    );

    // 下一帧仍是同一个同步后的窗口，不会再次搬动行。
    let resynced = host.runtime.for_items().len();
    host.render().expect("render the resized frame");
    assert_eq!(host.runtime.for_items().len(), resynced);
}

#[test]
fn an_offscreen_readback_does_not_swallow_a_row_band_change_during_the_defer() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    let scaled_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the repaint keeps the committed window"
    );

    // defer 生效期间新增行；离屏读回先提交了新快照。读回不能把这次
    // 行带变化当作“已经见过”，否则之后的绘制看到相同快照与相同行带，
    // 结构变化永远等不到重算。
    host.runtime
        .input("What needs to be done?", "Task 40")
        .expect("fill the draft");
    host.runtime.submit("Add task").expect("add a row");
    host.read_frame(MAIN).expect("read the offscreen frame");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the readback itself does not mount rows"
    );

    host.render().expect("render after the readback");
    let band = *host
        .scene(MAIN)
        .expect("resynced scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(
        band.total_rows(),
        41,
        "the band reports the row appended during the defer"
    );
    assert_eq!(band.first_row(), 0);
    assert!(
        (band.row_height() - scaled_height).abs() < 0.01,
        "the resync keeps the scaled row height"
    );
    assert!(
        host.runtime.for_items().len() < mounted_at_100,
        "the band change resyncs the window at the next render"
    );
}

#[test]
fn a_key_after_a_scale_repaint_keeps_an_unrendered_local_edit() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let owners_before: Vec<(RowId, u64, u32)> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| (item.row, item.instance, item.owner))
        .collect();
    let editors_before = mounted_row_editors(&host);
    assert!(owners_before.len() < 40, "the list is windowed");
    assert_eq!(
        editors_before.len(),
        owners_before.len(),
        "every mounted row has an editor"
    );

    // 焦点留在第一行：缩放后的 Tab 不会把焦点带出窗口。先画一帧让
    // 快照基线包含这次焦点变化，下面只看缩放本身。
    host.runtime
        .focus("Edit Task 0")
        .expect("focus the first row editor");
    host.render().expect("render the focus change");

    // 225% 重绘：场景换行高，已挂载行窗口不变。
    let row_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    let scaled_height = host.scene(MAIN).expect("scaled scene").row_bands()[0].row_height();
    assert!(
        scaled_height > row_height,
        "the repaint adopts the scaled row height"
    );
    assert_eq!(
        host.runtime.for_items().len(),
        owners_before.len(),
        "the repaint keeps the committed window"
    );

    // 重绘之后、下一次绘制之前留下本地编辑：快照 revision 前进，输入的
    // `ensure_scene` 走 stale 快照分支；行带没变，输入必须保留窗口，
    // 而不是按缩放后的行高卸载窗口外行并丢掉本地编辑状态。
    let last = owners_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    let rendered_revision = host.runtime.presentation_revision();
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.runtime
        .set_selection_node(node, 2, 5)
        .expect("select inside the local edit");
    assert_ne!(
        host.runtime.presentation_revision(),
        rendered_revision,
        "the unrendered local edit advances the snapshot revision"
    );
    let (caret_before, selection_before) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let edit = snapshot
            .find_label(&label)
            .expect("editor")
            .edit()
            .expect("edit state");
        (edit.caret(), edit.selection())
    };
    assert_eq!(selection_before, Some((2, 5)));

    // 真实投递的键盘消息（不是重绘）：输入前的场景同步看到 stale 快照。
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：消息目标是宿主持有的 HWND；pump 在返回后结算。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_TAB.0 as usize), LPARAM(0)) }
        .expect("post a Tab key");
    host.pump().expect("pump the posted key");
    assert!(
        host.windows.get(MAIN).expect("window").keyboard_modality,
        "the posted key reached the host"
    );

    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| (item.row, item.instance, item.owner))
            .collect::<Vec<_>>(),
        owners_before,
        "the stale-snapshot input keeps the mounted rows"
    );
    assert_eq!(
        mounted_row_editors(&host),
        editors_before,
        "mounted editors keep their Node IDs"
    );
    let scene = host.scene(MAIN).expect("scene after the key");
    assert!(
        (scene.row_bands()[0].row_height() - scaled_height).abs() < 0.01,
        "the key scene keeps the scaled row height"
    );
    assert_eq!(
        scene.row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label(&label)
        .expect("the edited row remains mounted");
    assert_eq!(
        element.text_value(),
        Some("local "),
        "the unrendered local edit survives the key input"
    );
    let edit = element.edit().expect("edit state");
    assert_eq!(
        edit.caret(),
        caret_before,
        "the caret survives the key input"
    );
    assert_eq!(
        edit.selection(),
        selection_before,
        "the selection survives the key input"
    );
}

#[test]
fn a_key_after_a_row_band_change_during_the_defer_resyncs_the_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    let scaled_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the repaint keeps the committed window"
    );

    // 结构变化后不重绘：下一条真实按键必须从 stale 快照比较行带，
    // 发现总数变化并重算窗口。
    host.runtime
        .input("What needs to be done?", "Task 40")
        .expect("fill the draft");
    host.runtime.submit("Add task").expect("add a row");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：消息目标是宿主持有的 HWND；pump 在返回后结算。
    unsafe { PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(VK_TAB.0 as usize), LPARAM(0)) }
        .expect("post a Tab key");
    host.pump().expect("pump the posted key");
    assert!(
        host.windows.get(MAIN).expect("window").keyboard_modality,
        "the posted key reached the host"
    );

    let band = *host
        .scene(MAIN)
        .expect("resynced scene")
        .row_bands()
        .first()
        .expect("the todo list band");
    assert_eq!(
        band.total_rows(),
        41,
        "the input path sees the row appended during the defer"
    );
    assert_eq!(band.first_row(), 0);
    assert!(
        (band.row_height() - scaled_height).abs() < 0.01,
        "the input resync keeps the scaled row height"
    );
    assert!(
        host.runtime.for_items().len() < mounted_at_100,
        "the band change resyncs the mounted window"
    );
}

#[test]
fn a_settings_broadcast_after_a_text_scale_change_keeps_the_mounted_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let owners_before: Vec<(RowId, u64, u32)> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| (item.row, item.instance, item.owner))
        .collect();
    let editors_before = mounted_row_editors(&host);
    assert!(owners_before.len() < 40, "the list is windowed");
    assert_eq!(
        editors_before.len(),
        owners_before.len(),
        "every mounted row has an editor"
    );
    let row_height = host.scene(MAIN).expect("scene").row_bands()[0].row_height();

    // 焦点留在第一行内（缩放后仍在视口顶部），本地编辑落在最后一行。
    host.runtime
        .focus("Edit Task 0")
        .expect("focus the first row editor");
    let last = owners_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.runtime
        .set_selection_node(node, 2, 5)
        .expect("select inside the local edit");
    host.render().expect("render the local edit");
    let (caret_before, selection_before) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let edit = snapshot
            .find_label(&label)
            .expect("editor")
            .edit()
            .expect("edit state");
        (edit.caret(), edit.selection())
    };
    assert_eq!(selection_before, Some((2, 5)));
    let revision = host.runtime.presentation_revision();

    // 真实广播：WM_SETTINGCHANGE 从窗口过程进入宿主，采样 225% 后立即
    // 重绘接收窗口。接收窗口在刷新期间已从映射取出，偏好副作用必须
    // 同样覆盖它，否则这次重绘会按新行高重算窗口并卸载行。
    host.settings_sample = Some(SystemPreferences::new(false, 225));
    let hwnd = host.hwnd(MAIN).expect("a live window");
    host.handle_message(hwnd, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0));

    assert_eq!(
        host.system_preferences(),
        SystemPreferences::new(false, 225),
        "the broadcast samples the injected scale"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "the broadcast repaint keeps the presented tree"
    );
    let scene = host.scene(MAIN).expect("scene after the broadcast");
    let scaled_height = scene.row_bands()[0].row_height();
    assert!(
        scaled_height > row_height,
        "the broadcast repaint adopts the scaled row height"
    );
    assert_eq!(
        scene.row_bands()[0].total_rows(),
        40,
        "the band still describes the full list"
    );
    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| (item.row, item.instance, item.owner))
            .collect::<Vec<_>>(),
        owners_before,
        "the broadcast keeps mounted rows, instances and owners"
    );
    assert_eq!(
        mounted_row_editors(&host),
        editors_before,
        "the broadcast keeps the mounted editors"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label(&label)
        .expect("the edited row remains mounted");
    assert_eq!(
        element.text_value(),
        Some("local "),
        "the local edit survives the broadcast"
    );
    let edit = element.edit().expect("edit state");
    assert_eq!(
        edit.caret(),
        caret_before,
        "the caret survives the broadcast"
    );
    assert_eq!(
        edit.selection(),
        selection_before,
        "the selection survives the broadcast"
    );
}

#[test]
fn an_idempotent_resize_after_a_text_scale_change_keeps_the_mounted_row_window() {
    let mut host = windowed_todo_host(40);
    host.render().expect("render at 100%");
    let mounted_at_100 = host.runtime.for_items().len();
    assert!(mounted_at_100 < 40, "the list is windowed");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    assert_eq!(
        host.runtime.for_items().len(),
        mounted_at_100,
        "the 225% repaint keeps the committed window"
    );
    let scaled_height = host.scene(MAIN).expect("scaled scene").row_bands()[0].row_height();

    let owners_before: Vec<(RowId, u64, u32)> = host
        .runtime
        .for_items()
        .iter()
        .map(|item| (item.row, item.instance, item.owner))
        .collect();
    let editors_before = mounted_row_editors(&host);

    // 本地编辑落在最后一行：同尺寸 resize 不能借机重算窗口。
    let last = owners_before.len() - 1;
    let label = format!("Edit Task {last}");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label(&label)
        .expect("the last mounted editor")
        .id();
    host.runtime
        .insert_text_node(node, "local ")
        .expect("leave a local edit");
    host.runtime
        .set_selection_node(node, 2, 5)
        .expect("select inside the local edit");
    host.render().expect("render the local edit");
    let (caret_before, selection_before) = {
        let snapshot = host.runtime.presentation().expect("snapshot");
        let edit = snapshot
            .find_label(&label)
            .expect("editor")
            .edit()
            .expect("edit state");
        (edit.caret(), edit.selection())
    };
    assert_eq!(selection_before, Some((2, 5)));

    // 客户区没有变化的 resize 是空操作：defer 与已挂载行窗口保持。
    let hwnd = host.hwnd(MAIN).expect("a live window");
    // 安全：HWND 在窗口条目析构前有效。
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let scale = dpi as f32 / 96.0;
    let (width, height) = client_size(hwnd).expect("client size");
    let logical_width = (width as f32 / scale).round() as u32;
    let logical_height = (height as f32 / scale).round() as u32;
    host.resize(MAIN, logical_width, logical_height)
        .expect("resize to the same size");
    assert_eq!(
        client_size(hwnd).expect("client size after the resize"),
        (width, height),
        "the same-size resize leaves the client area unchanged"
    );
    assert_eq!(
        host.runtime
            .for_items()
            .iter()
            .map(|item| (item.row, item.instance, item.owner))
            .collect::<Vec<_>>(),
        owners_before,
        "the same-size resize keeps mounted rows, instances and owners"
    );
    assert_eq!(
        mounted_row_editors(&host),
        editors_before,
        "the same-size resize keeps the mounted editors"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label(&label)
        .expect("the edited row remains mounted");
    assert_eq!(
        element.text_value(),
        Some("local "),
        "the local edit survives the same-size resize"
    );
    let edit = element.edit().expect("edit state");
    assert_eq!(
        edit.caret(),
        caret_before,
        "the caret survives the same-size resize"
    );
    assert_eq!(
        edit.selection(),
        selection_before,
        "the selection survives the same-size resize"
    );

    // 真正的尺寸变化仍然同步：更小的视口按缩放后的行高减少挂载行。
    // （不能假设“更高就挂载更多行”：225% 文本缩放下行高也变大，原 100%
    // 窗口留下的行数可能仍多于放大后的视口能容纳的行数。）
    let kept = host.runtime.for_items().len();
    host.resize(MAIN, logical_width, logical_height / 2)
        .expect("resize the window shorter");
    assert!(
        host.runtime.for_items().len() < kept,
        "the real resize resyncs the mounted window"
    );
    let scene = host.scene(MAIN).expect("resized scene");
    assert_eq!(
        scene.row_bands()[0].row_height(),
        scaled_height,
        "the resync keeps the scaled row height"
    );
    assert_eq!(scene.row_bands()[0].total_rows(), 40);
}

#[test]
fn a_text_scale_change_reclamps_the_scroll_offset() {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..40 {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
    }
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open a tall host");
    host.set_system_preferences(SystemPreferences::new(false, 225));
    host.render().expect("render at 225%");
    host.windows.get_mut(MAIN).expect("window").scroll_offset = 100_000;
    host.render().expect("clamp at 225%");
    let tall_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(tall_max > 400);
    assert_eq!(
        host.windows[MAIN].scroll_offset, tall_max,
        "the offset clamps to the scaled extent"
    );

    host.set_system_preferences(SystemPreferences::new(false, 100));
    host.render().expect("render at 100%");
    let short_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(
        short_max < tall_max,
        "the smaller text has a smaller content extent"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset, short_max,
        "the stored offset is re-clamped to the smaller extent"
    );
}

#[component]
fn HoverPathHost() -> MountResult<MountPlan> {
    view! {
        <view aria:label="row" class="bg-surface hover:bg-accent">
            <text aria:label="child">"child"</text>
        </view>
    }
}

#[test]
fn a_hover_path_styles_the_ancestor_without_a_snapshot_change() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(300, 200), |_| {
                view! { <HoverPathHost /> }
            })
        })
        .expect("declare the window");
    runtime.show(MAIN).expect("show the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("the first frame");
    let revision = host
        .runtime
        .presentation_revision_of(host.windows[MAIN].ctx)
        .expect("revision");
    let snapshot = host.runtime.presentation().expect("snapshot");
    let row = snapshot.find_label("row").expect("row").id();
    let child = snapshot.find_label("child").expect("child").id();
    let rect = host
        .scene(MAIN)
        .expect("scene")
        .node(child)
        .expect("child geometry")
        .rect();
    host.windows.get_mut(MAIN).expect("window").pointer = Some(Point::new(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
    ));
    host.render().expect("the hover frame");

    let window = host.windows.get(MAIN).expect("window");
    assert_eq!(window.hovered, Some(child), "the pointer hits the child");
    assert_eq!(
        window.interaction.hover_path(),
        [child, row].as_slice(),
        "the hover path is deepest → root"
    );
    assert!(
        window.interaction.generation() > 0,
        "a changed path advances the interaction generation"
    );
    let scene = host.scene(MAIN).expect("hover scene");
    assert_eq!(
        scene
            .node(row)
            .expect("row geometry")
            .resolved_style()
            .background(),
        Some(Color::Literal(
            Theme::light()
                .color(zenui_style::token::ColorToken::Accent)
                .expect("accent")
        )),
        "hover: applies to the ancestor in the path"
    );
    assert!(
        scene.node(child).expect("child geometry").hovered(),
        "the built-in hover visual stays on the deepest hit"
    );
    assert_eq!(
        host.runtime
            .presentation_revision_of(window.ctx)
            .expect("revision"),
        revision,
        "a hover path never touches the snapshot revision"
    );
    assert_eq!(
        scene.cache_key().interaction_generation(),
        window.interaction.generation()
    );
    assert_eq!(scene.cache_key().env_generation(), window.env_generation);
}

#[test]
fn keyboard_modality_advances_the_env_generation() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let revision = host.runtime.presentation_revision();
    let env_generation = host.windows.get(MAIN).expect("window").env_generation;
    send_msg(
        &mut host,
        MSG {
            message: WM_KEYDOWN,
            ..Default::default()
        },
    );
    let window = host.windows.get(MAIN).expect("window");
    assert!(window.keyboard_modality, "a key switches the modality");
    assert!(
        window.env_generation > env_generation,
        "focus modality advances the environment generation"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "modality does not touch the snapshot revision"
    );
}

#[test]
fn high_contrast_repaints_without_relayout_or_a_revision_change() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let revision = host.runtime.presentation_revision();
    let window = host.windows.get(MAIN).expect("window");
    let env_generation = window.env_generation;
    let geometry: Vec<_> = host
        .scene(MAIN)
        .expect("scene")
        .elements()
        .iter()
        .map(|element| (element.id(), element.rect()))
        .collect();
    let input = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("What needs to be done?")
        .expect("draft")
        .id();
    let before_tree = host.accessibility_tree(MAIN).expect("tree");
    let bounds = before_tree.logical_rect(before_tree.node(input).expect("input bounds"));

    host.set_system_preferences(SystemPreferences::new(true, 100));
    host.render().expect("the high-contrast frame");
    let window = host.windows.get(MAIN).expect("window");
    assert!(
        window.env_generation > env_generation,
        "high contrast advances the environment generation"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "high contrast does not touch the snapshot revision"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .elements()
            .iter()
            .map(|element| (element.id(), element.rect()))
            .collect::<Vec<_>>(),
        geometry,
        "high contrast does not relayout"
    );
    let tree = host.accessibility_tree(MAIN).expect("tree");
    assert_eq!(
        tree.logical_rect(tree.node(input).expect("input")),
        bounds,
        "high contrast leaves accessibility bounds unchanged"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .cache_key()
            .env_generation(),
        window.env_generation
    );
}

#[test]
fn a_dpi_scale_change_bumps_the_env_generation_without_a_revision_change() {
    let mut host = open_host();
    host.render().expect("the first frame");
    let revision = host.runtime.presentation_revision();
    let real_scale = host.scene(MAIN).expect("scene").viewport().scale();
    // 隐藏窗口无法改变机器的真实 DPI；写入一个确定不同于真实值的上次
    // scale，让下一次构建观察到 scale 变化，无论本机 DPI 是多少。
    let fake_scale = if (real_scale - 1.0).abs() < f32::EPSILON {
        2.0
    } else {
        1.0
    };
    let window = host.windows.get_mut(MAIN).expect("window");
    let env_generation = window.env_generation;
    window.last_viewport = Some(Viewport::new(480.0, 360.0, fake_scale).expect("viewport"));
    host.render().expect("the scaled frame");
    let scene = host.scene(MAIN).expect("scene");
    let window = host.windows.get(MAIN).expect("window");
    assert!(fake_scale != real_scale, "the test forces a scale change");
    assert!(
        window.env_generation > env_generation,
        "a viewport scale change advances the environment generation"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "DPI does not touch the snapshot revision"
    );
    assert_eq!(
        scene.viewport().scale(),
        real_scale,
        "the scene is rebuilt at the window's true scale"
    );
    assert_eq!(
        host.accessibility_tree(MAIN).expect("tree").scale(),
        real_scale,
        "the accessibility tree publishes the rebuilt scale"
    );
    assert_eq!(scene.cache_key().env_generation(), window.env_generation);
}

#[test]
fn only_a_scale_change_in_the_viewport_advances_the_environment() {
    let base = Viewport::new(480.0, 360.0, 1.0).expect("viewport");
    assert!(
        viewport_scale_changed(None, base),
        "the first viewport establishes the scale"
    );
    assert!(
        !viewport_scale_changed(
            Some(base),
            Viewport::new(600.0, 400.0, 1.0).expect("resize")
        ),
        "a same-scale resize keeps the environment generation"
    );
    assert!(
        viewport_scale_changed(Some(base), Viewport::new(480.0, 360.0, 2.0).expect("dpi")),
        "a scale change advances the environment generation"
    );
}

#[test]
fn scrolling_advances_the_env_generation_and_the_scene_key() {
    let mut host = open_host();
    for index in 0..100 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    host.windows.get_mut(MAIN).expect("the main window").wheel = wheel(WheelLines::Lines(3));
    let revision = host.runtime.presentation_revision();
    let base_key = host.scene(MAIN).expect("scene").cache_key();
    let env_generation = host.windows.get(MAIN).expect("window").env_generation;
    // 只滚几像素，停在已挂载的行内：跨行会另起结构 turn，这里的断言只
    // 针对纯平移。
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEWHEEL,
            wParam: WPARAM(((-8i16 as u16) as u32 as usize) << 16),
            ..Default::default()
        },
    );
    let scene = host.scene(MAIN).expect("scrolled scene");
    let window = host.windows.get(MAIN).expect("window");
    assert!(scene.scroll_offset() > 0, "the wheel tick really scrolled");
    assert_eq!(
        scene.scroll_offset(),
        window.scroll_offset,
        "the stored offset is the applied offset"
    );
    assert!(
        window.env_generation > env_generation,
        "a scroll advances the environment generation"
    );
    assert_ne!(
        scene.cache_key(),
        base_key,
        "the scene key tracks the translated geometry"
    );
    assert_eq!(
        scene.cache_key().env_generation(),
        window.env_generation,
        "the built scene carries the advanced generation"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "scrolling does not touch the snapshot revision"
    );
}
