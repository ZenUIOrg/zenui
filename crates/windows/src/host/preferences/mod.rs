//! Windows 系统偏好采样与场景环境。
//!
//! 高对比度与文本缩放来自系统设置，界面方向来自用户 UI 语言，滚轮行数来自
//! `SPI_GETWHEELSCROLLLINES`；读取失败时使用固定缺省。偏好不进入呈现快照：
//! 变化只推进窗口的环境代际并请求重绘（ADR-0022），因此 revision 不变时
//! 场景、布局与无障碍几何也能失效。

use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::SystemServices::{
    LANG_ARABIC, LANG_CENTRAL_KURDISH, LANG_DARI, LANG_DIVEHI, LANG_HEBREW, LANG_KASHMIRI,
    LANG_PASHTO, LANG_PERSIAN, LANG_SINDHI, LANG_SYRIAC, LANG_UIGHUR, LANG_URDU,
};
use zenui_style::Direction;
use zenui_style::cascade::{ColorRgba, SystemColorPalette};
use zenui_style::theme::Theme;

use super::*;

/// Windows 没有公开的 Yiddish 常量；主语言 ID 是 0x3D。
const LANG_YIDDISH: u32 = 61;

impl Host {
    /// 宿主当前采用的系统偏好。
    ///
    /// 可见宿主在启动与 `WM_SETTINGCHANGE` 时采样；隐藏宿主默认不读取系统设置。
    pub const fn system_preferences(&self) -> SystemPreferences {
        self.system_preferences
    }

    /// 替换宿主的系统偏好；变化让所有存活窗口在下一帧重绘。
    ///
    /// 偏好属于宿主输入，不修改应用模型、不触发 `on:input`，也不改变呈现版本。
    pub fn set_system_preferences(&mut self, preferences: SystemPreferences) {
        self.refresh_system_preferences(preferences);
    }

    /// 替换系统偏好采样 provider；下一次系统设置广播时生效。
    ///
    /// 隐藏宿主与测试可以注入自己的实现，避免读取真实系统设置；默认实现读取
    /// Windows 无障碍设置。
    pub fn set_system_preferences_provider(
        &mut self,
        provider: impl SystemPreferencesProvider + 'static,
    ) {
        self.preferences_provider = Box::new(provider);
    }

    /// 当前所有窗口共用的界面方向。
    pub const fn direction(&self) -> Direction {
        self.direction
    }

    /// 替换界面方向；变化推进每个窗口的环境代际并请求重绘。
    ///
    /// 方向是窗口/应用级环境输入，不修改应用模型、不触发 `on:input`，也不
    /// 改变呈现快照 revision。窗口级覆盖不在本契约内：一个运行时的窗口共享
    /// 同一份方向。
    pub fn set_direction(&mut self, direction: Direction) {
        if self.direction == direction {
            return;
        }
        self.direction = direction;
        // 方向是布局输入：推进环境代际并请求重绘（ADR-0022）。行高与行带不
        // 随方向变化，因此不设置 defer_row_window_sync。
        for window in self.windows.values_mut() {
            window.paint_requested = true;
            bump_env_generation(window);
        }
    }

    pub(super) fn refresh_system_preferences(&mut self, preferences: SystemPreferences) -> bool {
        if self.system_preferences == preferences {
            return false;
        }
        self.system_preferences = preferences;
        for window in self.windows.values_mut() {
            note_preference_change(window);
        }
        true
    }

    pub(super) fn current_system_preferences(&mut self) -> SystemPreferences {
        #[cfg(test)]
        {
            if let Some(preferences) = self.settings_sample {
                return preferences;
            }
        }
        self.preferences_provider.sample()
    }
}

/// `SPI_GETWHEELSCROLLLINES` 的哨兵值：一个 notch 滚动一页。
pub(super) const WHEEL_PAGESCROLL: u32 = u32::MAX;
/// 查询失败时的缺省行数；与 Windows 的常用缺省一致。
pub(super) const DEFAULT_WHEEL_LINES: u32 = 3;
pub(super) fn system_wheel_lines() -> WheelLines {
    let mut lines = DEFAULT_WHEEL_LINES;
    // 安全：pvParam 指向本地 u32；SPI_GETWHEELSCROLLLINES 只写入该值。
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&raw mut lines).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if result.is_err() {
        return WheelLines::Lines(DEFAULT_WHEEL_LINES);
    }
    wheel_lines_from(lines)
}

/// 把 `SPI_GETWHEELSCROLLLINES` 的原始值映射为滚动单位。
pub(super) fn wheel_lines_from(lines: u32) -> WheelLines {
    match lines {
        0 => WheelLines::Disabled,
        WHEEL_PAGESCROLL => WheelLines::Page,
        lines => WheelLines::Lines(lines),
    }
}

/// 采样当前 Windows 偏好；读取失败或值缺失时使用默认值。
pub(super) fn sample_system_preferences() -> SystemPreferences {
    let high_contrast = high_contrast_enabled();
    SystemPreferences::new(high_contrast, text_scale_percent())
        .with_forced_colors(high_contrast)
        .with_reduced_motion(!client_area_animation_enabled())
        .with_system_dark(system_apps_use_dark_theme())
}

/// 读取 Windows 应用明暗主题注册表键（`AppsUseLightTheme == 0` 表示深色）；缺失时返回 `None`。
pub(super) fn system_apps_use_dark_theme() -> Option<bool> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // 安全：键名与值名是静态字符串，输出缓冲区与长度匹配。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status == ERROR_SUCCESS && size == size_of::<u32>() as u32 {
        Some(value == 0)
    } else {
        None
    }
}

/// 将 Win32 原生标题栏深浅色属性同步到 `HWND`（Windows 10 20H1+ / Windows 11）。
pub(super) fn apply_window_dark_title_bar(hwnd: HWND, dark: bool) {
    let value = windows::core::BOOL::from(dark);
    // 安全：`DWMWA_USE_IMMERSIVE_DARK_MODE` 接收 4 字节 `BOOL`；旧系统或无 DWM 时忽略返回错误。
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const value).cast::<c_void>(),
            size_of::<windows::core::BOOL>() as u32,
        );
    }
}

/// 将 Windows `HighContrastColors` + `COLOR_HOTLIGHT` 投影为 CSS 级联 [`SystemColorPalette`]。
pub(super) fn system_color_palette_from_high_contrast(
    colors: HighContrastColors,
    link_color: [u8; 4],
) -> SystemColorPalette {
    let rgba = |c: [u8; 4]| ColorRgba::new(c[0], c[1], c[2], c[3]);
    let canvas = rgba(colors.window);
    let canvas_text = rgba(colors.window_text);
    let link = rgba(link_color);
    let button_face = rgba(colors.button_face);
    let button_border = rgba(colors.window_frame);
    let highlight = rgba(colors.highlight);
    let highlight_text = rgba(colors.highlight_text);
    let gray_text = rgba(colors.gray_text);
    SystemColorPalette {
        canvas,
        canvas_text,
        link_text: link,
        visited_text: link,
        active_text: link,
        button_face,
        button_text: canvas_text,
        button_border,
        field: canvas,
        field_text: canvas_text,
        highlight,
        highlight_text,
        selected_item: highlight,
        selected_item_text: highlight_text,
        mark: highlight,
        mark_text: highlight_text,
        gray_text,
        accent_color: highlight,
        accent_color_text: highlight_text,
    }
}

/// 系统的客户端区域动画开关；读取失败按开启处理（不减少动态）。
///
/// 该开关对应“在 Windows 中显示动画”，是系统级的减少动态来源。返回值只在
/// 读取成功且显式关闭时为 `false`。
pub(super) fn client_area_animation_enabled() -> bool {
    let mut enabled = 0u32;
    // 安全：pvParam 指向本地 BOOL；SPI_GETCLIENTAREAANIMATION 只写入该值。
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    result.is_err() || enabled != 0
}

/// 系统用户界面的方向；按用户默认 UI 语言的主语言 ID 判断。
///
/// 只有以 RTL 文字书写的语言产生 [`Direction::Rtl`]；未知、中性或读取失败
/// 的语言保持 LTR。语言切换通常需要重新登录，因此宿主只在启动时采样，
/// 应用也可以通过 `HostConfig::with_direction` 显式覆盖。
pub(super) fn system_direction() -> Direction {
    // 安全：GetUserDefaultUILanguage 没有指针参数，只返回当前用户的 LANGID。
    direction_from_language_id(unsafe { GetUserDefaultUILanguage() })
}

pub(super) fn direction_from_language_id(language_id: u16) -> Direction {
    let primary = u32::from(language_id & 0x03FF);
    let rtl = matches!(
        primary,
        LANG_ARABIC
            | LANG_HEBREW
            | LANG_PERSIAN
            | LANG_URDU
            | LANG_PASHTO
            | LANG_SINDHI
            | LANG_UIGHUR
            | LANG_YIDDISH
            | LANG_DIVEHI
            | LANG_SYRIAC
            | LANG_KASHMIRI
            | LANG_DARI
            | LANG_CENTRAL_KURDISH
    );
    if rtl { Direction::Rtl } else { Direction::Ltr }
}

/// Windows 原生的系统偏好采样；宿主默认安装它。
pub(crate) struct NativeSystemPreferencesProvider;

impl SystemPreferencesProvider for NativeSystemPreferencesProvider {
    fn sample(&mut self) -> SystemPreferences {
        sample_system_preferences()
    }
}

pub(super) fn high_contrast_enabled() -> bool {
    let mut high_contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // 安全：cbSize 与缓冲区一致，API 只写入这个结构。
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            high_contrast.cbSize,
            Some((&mut high_contrast as *mut HIGHCONTRASTW).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
    };
    result.is_ok() && high_contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
}

pub(super) fn text_scale_percent() -> u16 {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // 安全：键名与值名是静态字符串，输出缓冲区与长度匹配。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Accessibility"),
            w!("TextScaleFactor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status == ERROR_SUCCESS && size == size_of::<u32>() as u32 {
        u16::try_from(value).unwrap_or(100)
    } else {
        100
    }
}

pub(super) fn high_contrast_colors() -> HighContrastColors {
    HighContrastColors {
        window: system_color(COLOR_WINDOW),
        window_text: system_color(COLOR_WINDOWTEXT),
        button_face: system_color(COLOR_BTNFACE),
        button_highlight: system_color(COLOR_BTNHIGHLIGHT),
        button_shadow: system_color(COLOR_BTNSHADOW),
        gray_text: system_color(COLOR_GRAYTEXT),
        highlight: system_color(COLOR_HIGHLIGHT),
        highlight_text: system_color(COLOR_HIGHLIGHTTEXT),
        window_frame: system_color(COLOR_WINDOWFRAME),
    }
}

pub(super) fn system_color(index: SYS_COLOR_INDEX) -> [u8; 4] {
    // 安全：GetSysColor 只读取当前主题的缓存颜色，没有指针参数。
    let value = unsafe { GetSysColor(index) };
    [
        (value & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        ((value >> 16) & 0xFF) as u8,
        255,
    ]
}

/// 系统光标闪烁周期（毫秒）：`INFINITE`（`u32::MAX`）表示用户禁用光标闪烁（返回 `None`），
/// 失败（`0`）回退到 Windows 默认 `530ms`，其余夹取到合理区间 `100..=5000ms`。
pub(super) fn system_caret_blink_ms() -> Option<u32> {
    // 安全：GetCaretBlinkTime 无指针参数，直接读取当前用户的闪烁周期设置。
    let raw = unsafe { GetCaretBlinkTime() };
    caret_blink_ms_from_raw(raw)
}

pub(super) const fn caret_blink_ms_from_raw(raw: u32) -> Option<u32> {
    if raw == u32::MAX {
        None
    } else if raw == 0 {
        Some(window::CARET_BLINK_MS)
    } else if raw < 100 {
        Some(100)
    } else if raw > 5_000 {
        Some(5_000)
    } else {
        Some(raw)
    }
}

/// 系统辅助功能光标宽度（`SPI_GETCARETWIDTH`，1..=20 逻辑像素；失败回退 `1`）。
pub(super) fn system_caret_width_px() -> u32 {
    let mut width = 1u32;
    // 安全：pvParam 指向本地 u32，SPI_GETCARETWIDTH 只写入该值。
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCARETWIDTH,
            0,
            Some((&raw mut width).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok { width.clamp(1, 20) } else { 1 }
}

/// 按窗口实时 DPI 查询系统双击时间与容差盒，换算为逻辑像素并保底 `>= 4.0px` 防止高 DPI 塌陷。
///
/// `PointerSettings` 以单一逻辑像素阈值建模双击盒；取 `SM_CXDOUBLECLK.max(SM_CYDOUBLECLK)` 保证
/// X/Y 两轴都不紧于系统设定。
pub(super) fn system_double_click_settings(hwnd: HWND) -> PointerSettings {
    // 安全：只查询窗口当前 DPI 与系统双击度量。
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let scale = dpi as f32 / 96.0;
    let dx = unsafe { GetSystemMetricsForDpi(SM_CXDOUBLECLK, dpi) };
    let dy = unsafe { GetSystemMetricsForDpi(SM_CYDOUBLECLK, dpi) };
    let raw_px = if dx > 0 || dy > 0 {
        dx.max(dy) as f32
    } else {
        unsafe { GetSystemMetrics(SM_CXDOUBLECLK).max(GetSystemMetrics(SM_CYDOUBLECLK)) }.max(4)
            as f32
    };
    let distance = (raw_px / scale).max(4.0);
    let time_ms = unsafe { GetDoubleClickTime() }.max(100);
    PointerSettings::new(Duration::from_millis(u64::from(time_ms)), distance)
}

pub(super) fn scene_env(
    host: &Host,
    window: &WindowHost,
    kb_pressed: Option<NodeId>,
    appearance: Appearance,
    colors: impl FnOnce() -> HighContrastColors,
) -> SceneEnv {
    let preferences = host.system_preferences;
    let cached_theme = || match appearance {
        Appearance::Light => host.theme_light.clone(),
        Appearance::Dark => host.theme_dark.clone(),
    };
    let (theme, system_colors) = if preferences.high_contrast() || preferences.forced_colors() {
        let hc = colors();
        let theme = if preferences.high_contrast() {
            Theme::high_contrast(hc)
        } else {
            cached_theme()
        };
        let palette = system_color_palette_from_high_contrast(hc, system_color(COLOR_HOTLIGHT));
        (theme, Some(palette))
    } else {
        (cached_theme(), None)
    };
    let mut env = SceneEnv::with_base_theme(theme)
        .with_direction(host.direction)
        .with_icons(Arc::clone(&host.icons))
        .with_images(Arc::clone(&host.images))
        .with_hovered(window.hovered)
        .with_drag_over(window.drag_over)
        .with_pressed(window.pressed.or(kb_pressed))
        .with_focus_visible(window.keyboard_modality)
        .with_access_keys_visible(window.access_keys_visible)
        .with_window_active(window.window_focused)
        .with_caret_width(host.caret_width_px as f32)
        .with_scroll_offset(window.scroll_offset)
        .with_scroll_offsets(
            window
                .container_offsets
                .iter()
                .map(|(node, offset)| (*node, *offset))
                .collect::<Vec<_>>(),
        )
        .with_text_scale_percent(preferences.text_scale_percent())
        .with_high_contrast(preferences.high_contrast())
        .with_forced_colors(preferences.forced_colors())
        .with_reduced_motion(preferences.reduced_motion())
        .with_env_generation(window.env_generation);
    if let Some(palette) = system_colors {
        env = env.with_system_colors(palette);
    }
    env
}

pub(super) fn bump_env_generation(window: &mut WindowHost) {
    window.env_generation = window.env_generation.wrapping_add(1);
}

/// 环境偏好变化的窗口副作用：请求重绘、推进环境代际并保留已挂载行窗口。
///
/// 文本缩放与高对比度不进入快照；环境代际推进让场景、布局与无障碍几何在
/// revision 不变时也能失效。行高变化不重算挂载窗口，否则会卸载窗口外行并
/// 推进树 revision（ADR-0022）。`WM_SETTINGCHANGE` 的接收窗口已从映射取出，
/// 批量刷新覆盖不到它，必须单独调用这里，两条路径才不会分叉。
pub(super) fn note_preference_change(window: &mut WindowHost) {
    window.paint_requested = true;
    window.defer_row_window_sync = true;
    bump_env_generation(window);
}

/// class token 与绘制调色板共同使用的主题；随外观与系统高对比度选择。
///
/// 场景把主题解析成绘制调色板，宿主不再单独选择调色板。高对比度需要宿主
/// 采样的系统颜色；`colors` 只在高对比度分支调用，且覆盖应用明暗外观而不
/// 改写应用主题状态。
#[cfg(test)]
pub(super) fn theme_for(
    appearance: Appearance,
    preferences: SystemPreferences,
    colors: impl FnOnce() -> HighContrastColors,
) -> Theme {
    if preferences.high_contrast() {
        return Theme::high_contrast(colors());
    }
    match appearance {
        Appearance::Light => Theme::light(),
        Appearance::Dark => Theme::dark(),
    }
}
