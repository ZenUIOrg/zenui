//! 可见 gallery 原生入口；debug 构建保留控制台便于诊断。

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
    let mut runtime = zenui::Runtime::new();
    zenui_gallery::open_gallery_window(&mut runtime)?;
    let config = zenui_windows::HostConfig::visible()
        .with_text_assets(zenui_gallery::text_assets())
        .with_images(zenui_gallery::gallery_images());
    let mut host = zenui_windows::Host::open(runtime, config)?;
    host.run()?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "ZenUI Gallery needs the Windows host; run `cargo test -p zenui-gallery` for the headless matrix."
    );
}
