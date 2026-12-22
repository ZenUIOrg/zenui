//! CSS 滚动扩展 GPU 像素读回回归：`scrollbar-color`、`scrollbar-gutter` 与持久纹理局部编码零偏差校验。

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_render::{
    GpuContext, GpuRenderer, InteractionPaths, PaintCache, PersistentTarget, RenderError,
    RenderTargetConfig, Scene, SceneCache, SceneEnv, Viewport, planned_encode_ops_for_target, wgpu,
};

fn gpu_context() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(ctx) => Some(ctx),
        Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
            eprintln!("skipping scroll_extensions GPU test: {error}");
            None
        }
        Err(error) => panic!("unexpected GPU context error: {error}"),
    }
}

fn dark_theme() -> Theme {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color([16, 16, 16, 255]),
        )
        .expect("bg");
    theme
}

fn readback_rgba(ctx: &GpuContext, texture: &wgpu::Texture, w: u32, h: u32) -> (Vec<u8>, u32) {
    let row =
        (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buf = ctx.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("scroll-ext-readback"),
        size: u64::from(row) * u64::from(h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = ctx.device().create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    ctx.queue().submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    ctx.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let mapped = buf.slice(..).get_mapped_range().expect("map").to_vec();
    buf.unmap();
    (mapped, row)
}

fn render_offscreen_rgba(ctx: &GpuContext, scene: &Scene, w: u32, h: u32) -> (Vec<u8>, u32) {
    let fmt = wgpu::TextureFormat::Bgra8Unorm;
    let tex = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("scroll-ext-target"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: fmt,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    let mut renderer = GpuRenderer::new(
        ctx,
        RenderTargetConfig::new(fmt, w as u16, h as u16).expect("cfg"),
    );
    let mut enc = ctx.device().create_command_encoder(&Default::default());
    renderer.render(scene, &view, &mut enc).expect("gpu render");
    ctx.queue().submit([enc.finish()]);
    readback_rgba(ctx, &tex, w, h)
}

fn px_at(data: &[u8], row: u32, x: u32, y: u32) -> [u8; 4] {
    let i = (y * row + x * 4) as usize;
    // Convert BGRA8 readback to RGBA8 for color assertions.
    [data[i + 2], data[i + 1], data[i], data[i + 3]]
}

#[test]
fn gpu_scrollbar_color_and_tailwind_render_exact_thumb_and_track_pixels() {
    let Some(ctx) = gpu_context() else { return };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="position: relative; width: 280px; height: 140px; background: #101010">
                <view
                    aria:label="css-bar"
                    style="position: absolute; left: 0px; top: 0px; width: 120px; height: 120px; overflow-y: scroll; background: #202020; scrollbar-color: #ff0000 #0000ff"
                >
                    <view style="width: 100px; height: 360px; background: #202020" />
                </view>
                <view
                    aria:label="tw-bar"
                    class="absolute left-[140px] top-0 w-[120px] h-[120px] overflow-y-scroll bg-[#202020] scrollbar-thumb-[#00ff00] scrollbar-track-[#ffff00]"
                >
                    <view style="width: 100px; height: 360px; background: #202020" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(dark_theme());
    let sc = Scene::build_with(
        &snap,
        Viewport::new(280.0, 140.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scene");
    let (data, row) = render_offscreen_rgba(&ctx, &sc, 280, 140);

    let css_id = snap.find_label("css-bar").unwrap().id();
    let tw_id = snap.find_label("tw-bar").unwrap().id();
    let css_bar = sc
        .scrollbars()
        .iter()
        .find(|b| b.container() == Some(css_id))
        .expect("css bar");
    let tw_bar = sc
        .scrollbars()
        .iter()
        .find(|b| b.container() == Some(tw_id))
        .expect("tw bar");

    // Sample thumb center and bottom of track (below thumb).
    let css_thumb_px = px_at(
        &data,
        row,
        (css_bar.thumb().x + css_bar.thumb().width * 0.5) as u32,
        (css_bar.thumb().y + css_bar.thumb().height * 0.5) as u32,
    );
    let css_track_px = px_at(
        &data,
        row,
        (css_bar.track().x + css_bar.track().width * 0.5) as u32,
        (css_bar.track().bottom() - 4.0) as u32,
    );
    assert!(
        css_thumb_px[0] >= 245 && css_thumb_px[1] <= 10 && css_thumb_px[2] <= 10,
        "explicit scrollbar-color thumb must be red, got {css_thumb_px:?}"
    );
    assert!(
        css_track_px[0] <= 10 && css_track_px[1] <= 10 && css_track_px[2] >= 245,
        "explicit scrollbar-color track must be blue, got {css_track_px:?}"
    );

    let tw_thumb_px = px_at(
        &data,
        row,
        (tw_bar.thumb().x + tw_bar.thumb().width * 0.5) as u32,
        (tw_bar.thumb().y + tw_bar.thumb().height * 0.5) as u32,
    );
    let tw_track_px = px_at(
        &data,
        row,
        (tw_bar.track().x + tw_bar.track().width * 0.5) as u32,
        (tw_bar.track().bottom() - 4.0) as u32,
    );
    assert!(
        tw_thumb_px[0] <= 10 && tw_thumb_px[1] >= 245 && tw_thumb_px[2] <= 10,
        "Tailwind scrollbar-thumb-[#00ff00] must be green, got {tw_thumb_px:?}"
    );
    assert!(
        tw_track_px[0] >= 245 && tw_track_px[1] >= 245 && tw_track_px[2] <= 10,
        "Tailwind scrollbar-track-[#ffff00] must be yellow, got {tw_track_px:?}"
    );
}

#[test]
fn gpu_scrollbar_gutter_separates_child_content_from_gutter_strips() {
    let Some(ctx) = gpu_context() else { return };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="position: relative; width: 220px; height: 390px; background: #000000">
                <view
                    aria:label="stable"
                    style="position: absolute; left: 0px; top: 0px; width: 200px; height: 120px; overflow-y: scroll; scrollbar-gutter: stable; background: #000000; scrollbar-color: #ff0000 #0000ff"
                >
                    <view style="width: 100%; height: 300px; background: #00ff00" />
                </view>
                <view
                    aria:label="both"
                    style="position: absolute; left: 0px; top: 130px; width: 200px; height: 120px; overflow-y: scroll; scrollbar-gutter: stable both-edges; background: #000000; scrollbar-color: #ff0000 #0000ff"
                >
                    <view style="width: 100%; height: 300px; background: #00ff00" />
                </view>
                <view
                    aria:label="padding-clip-gutter"
                    style="position: absolute; left: 0px; top: 260px; width: 200px; height: 120px; border: 4px solid #ffffff; overflow-x: hidden; overflow-y: auto; scrollbar-gutter: stable; background: #ff00ff; background-clip: padding-box"
                >
                    <view style="width: 220px; height: 60px; background: #00ffff" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let env = SceneEnv::default().with_theme(dark_theme());
    let sc = Scene::build_with(
        &snap,
        Viewport::new(220.0, 390.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scene");
    let (data, row) = render_offscreen_rgba(&ctx, &sc, 220, 390);

    // `stable`: child occupies x=0..184 (green); right gutter x=184..200 holds red thumb at x=192, y=20.
    assert_eq!(px_at(&data, row, 10, 60), [0, 255, 0, 255]);
    assert_eq!(px_at(&data, row, 180, 60), [0, 255, 0, 255]);
    let right_thumb = px_at(&data, row, 192, 20);
    assert!(
        right_thumb[0] >= 245 && right_thumb[1] <= 10,
        "reserved gutter strip renders scrollbar thumb cleanly without green bleed: {right_thumb:?}"
    );

    // `stable both-edges`: left gutter x=0..16 stays container background (black), child starts at x=16.
    assert_eq!(
        px_at(&data, row, 8, 190),
        [0, 0, 0, 255],
        "left symmetric gutter strip must remain unobstructed background"
    );
    assert_eq!(
        px_at(&data, row, 24, 190),
        [0, 255, 0, 255],
        "child starts cleanly after left gutter"
    );

    // Vertically non-overflowing `scrollbar-gutter: stable` + `background-clip: padding-box` with a
    // 220px wide child: horizontal overflow is clipped at the gutter inner edge x=180 (cyan in x=4..180),
    // while unoccupied right gutter x=180..196 paints container background (#ff00ff) as an extension of
    // padding per CSS Overflow 3, inside the 4px white border.
    assert_eq!(
        px_at(&data, row, 40, 290),
        [0, 255, 255, 255],
        "child fills content area inside gutter"
    );
    assert_eq!(
        px_at(&data, row, 188, 290),
        [255, 0, 255, 255],
        "unoccupied gutter strip must paint container background under background-clip: padding-box"
    );
    assert_eq!(
        px_at(&data, row, 198, 290),
        [255, 255, 255, 255],
        "border stays outside gutter strip"
    );
}

#[test]
fn gpu_scrollbar_color_hover_persistent_partial_encode_zero_pixel_diff() {
    let Some(ctx) = gpu_context() else { return };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="position: relative; width: 240px; height: 140px; background: #101010">
                <view
                    aria:label="bar-box"
                    class="absolute left-[10px] top-[10px] w-[100px] h-[120px] overflow-y-scroll bg-[#202020] scrollbar-thumb-[#ff0000] scrollbar-track-[#0000ff] hover:scrollbar-thumb-[#00ff00]"
                >
                    <view style="width: 80px; height: 300px; background: #202020" />
                </view>
                <view style="position: absolute; left: 130px; top: 10px; width: 100px; height: 120px; background: #334455" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let bar_id = snap.find_label("bar-box").unwrap().id();
    let vp = Viewport::new(240.0, 140.0, 1.0).expect("vp");
    let fmt = wgpu::TextureFormat::Bgra8Unorm;
    let mut renderer = GpuRenderer::new(&ctx, RenderTargetConfig::new(fmt, 240, 140).expect("cfg"));
    let mut persistent = PersistentTarget::new();
    let mut paint = PaintCache::new();
    let mut cache = SceneCache::new();

    // Frame 1: idle.
    let env1 = SceneEnv::default().with_theme(dark_theme());
    let s1 = Scene::build_cached(&snap, vp, &env1, &InteractionPaths::default(), &mut cache)
        .expect("s1");
    let mut enc1 = ctx.device().create_command_encoder(&Default::default());
    let st1 = renderer
        .render_prepared_persistent(&s1, &mut paint, &mut persistent, &mut enc1)
        .expect("r1");
    ctx.queue().submit([enc1.finish()]);
    persistent.commit_submitted(s1.build_id(), !st1.partial_encode());
    paint.commit();

    // Frame 2: hover changes `scrollbar-thumb` to green -> partial encode matches full render 0-diff!
    let env2 = SceneEnv::default()
        .with_theme(dark_theme())
        .with_hovered(Some(bar_id))
        .with_env_generation(1);
    let paths2 = InteractionPaths::new(vec![bar_id], vec![], vec![], 1);
    let s2 = Scene::build_cached(&snap, vp, &env2, &paths2, &mut cache).expect("s2");
    let _ = paint.prepare(&s2);
    let (planned_ops, planned_partial) =
        planned_encode_ops_for_target(&s2, &paint, &persistent, 1.0);
    let mut enc2 = ctx.device().create_command_encoder(&Default::default());
    let st2 = renderer
        .render_prepared_persistent(&s2, &mut paint, &mut persistent, &mut enc2)
        .expect("r2");
    ctx.queue().submit([enc2.finish()]);
    persistent.commit_submitted(s2.build_id(), !st2.partial_encode());
    paint.commit();

    assert_eq!(st2.partial_encode(), planned_partial);
    assert_eq!(st2.ops_encoded(), planned_ops);
    assert!(
        st2.partial_encode(),
        "scrollbar-color hover must use partial encode"
    );

    let (pers_px, pers_row) = readback_rgba(
        &ctx,
        persistent.texture().expect("persistent tex"),
        240,
        140,
    );
    let (full_px, full_row) = render_offscreen_rgba(&ctx, &s2, 240, 140);
    assert_eq!(pers_row, full_row);
    for y in 0..140u32 {
        for x in 0..240u32 {
            assert_eq!(
                px_at(&pers_px, pers_row, x, y),
                px_at(&full_px, full_row, x, y),
                "pixel mismatch at ({x}, {y})"
            );
        }
    }
}
