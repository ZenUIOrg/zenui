//! 可见的彩色字形 gallery：应用交付的 COLR/CPAL 测试字体在真实宿主中显示
//! 横幅、编辑器与一行说明。系统字体不参与 shaping。
//!
//! Run with `cargo run -p zenui-windows --example color_glyph_gallery --locked`.
//! 夹具来自 `zenui-test-support`；它是合成的公有领域字体，只用于绘制与
//! 验收，不是产品 Emoji 字体。

#![allow(unused_braces)]

// `zenui-macro` 展开使用 `::zenui::…` 绝对路径；把 runtime 暴露为 `zenui`。
#[cfg(windows)]
extern crate zenui_runtime as zenui;

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use zenui_macro::view;
    use zenui_render::{FontAsset, TextAssets};
    use zenui_runtime::prelude::*;

    let mut runtime = Runtime::new();
    runtime.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .titled("ZenUI Color Glyphs")
                .sized(560, 320),
            |_| {
                let value = signal(String::from("A\u{1F600}"));
                view! {
                    <view role="main" class="flex flex-col gap-3 p-6 bg-surface">
                        <text class="text-2xl">"Color glyphs A \u{1F600}"</text>
                        <view class="h-10">
                            <text-input
                                aria:label="Emoji editor"
                                value={value}
                                on:input={move |next: String| value.set(next)}
                            />
                        </view>
                        <text class="text-sm text-muted">
                            "App-delivered font; system fallback off"
                        </text>
                    </view>
                }
            },
        )?;
        Ok(())
    })?;

    let assets = TextAssets::new("ZenUI Color Colr")
        .with_font(FontAsset::new(zenui_test_support::COLOR_EMOJI_COLR));
    let config = zenui_windows::HostConfig::visible().with_text_assets(assets);
    let mut host = zenui_windows::Host::open(runtime, config)?;
    host.run()?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
