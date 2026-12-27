//! 可见 gallery 原生入口；debug 构建保留控制台便于诊断。
//!
//! 可选启动参数：
//! - `--rtl`：以 `Direction::Rtl` 启动宿主并同步顶栏 RTL 开关，实测 `:dir(rtl)` 与 `rtl:-scale-x-100`。
//! - `--dark`：以深色外观启动窗口。
//! - `--high-contrast`：以高对比度系统偏好启动窗口。
//! - `--page=<icons|alert|aspect-ratio|avatar|badge|button|button-group|card|checkbox|empty|item|kbd|label|marker|progress|radio-group|separator|skeleton|slider|spinner|switch|toggle|toggle-group>`：指定初始打开的页面（默认 `icons`）。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    if let Err(error) = run() {
        zenui_windows::show_startup_error("ZenUI Gallery", &error.to_string());
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rtl = args.iter().any(|arg| arg == "--rtl");
    let dark = args.iter().any(|arg| arg == "--dark");
    let high_contrast = args.iter().any(|arg| arg == "--high-contrast");
    let initial_page = args
        .iter()
        .find_map(|arg| arg.strip_prefix("--page="))
        .and_then(zenui_gallery::Page::from_name)
        .unwrap_or(zenui_gallery::Page::Icons);

    let mut runtime = zenui::Runtime::new();
    zenui_gallery::open_gallery_window_with(
        &mut runtime,
        zenui_gallery::GalleryLaunchOptions::new()
            .initial_page(initial_page)
            .initial_rtl(rtl),
    )?;

    let mut config = zenui_windows::HostConfig::visible()
        .with_icons(zenui_gallery::gallery_icons())
        .with_images(zenui_gallery::gallery_images());
    if dark {
        config = config.with_appearance(zenui::presentation::Appearance::Dark);
    }
    if rtl {
        config = config.with_direction(zenui::style::Direction::Rtl);
    }
    if high_contrast {
        config = config.with_system_preferences(zenui_windows::SystemPreferences::new(true, 100));
    }
    let mut host = zenui_windows::Host::open(runtime, config)?;
    host.run()?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("ZenUI Gallery requires the Windows visible host.");
}
