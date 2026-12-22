//! 可见 gallery 原生入口；debug 构建保留控制台便于诊断。
//!
//! 可选启动参数：
//! - `--rtl`：以 `Direction::Rtl` 启动宿主，用于实测 `:dir(rtl)` 与 `rtl:-scale-x-100`。
//! - `--dark`：以深色外观启动窗口。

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
    let rtl = std::env::args().any(|arg| arg == "--rtl");
    let dark = std::env::args().any(|arg| arg == "--dark");

    let mut runtime = zenui::Runtime::new();
    zenui_gallery::open_gallery_window(&mut runtime)?;

    let mut config =
        zenui_windows::HostConfig::visible().with_icons(zenui_gallery::gallery_icons());
    if dark {
        config = config.with_appearance(zenui::presentation::Appearance::Dark);
    }
    if rtl {
        config = config.with_direction(zenui::style::Direction::Rtl);
    }
    let mut host = zenui_windows::Host::open(runtime, config)?;
    host.run()?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("ZenUI Gallery requires the Windows visible host.");
}
