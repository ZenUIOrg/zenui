//! Stage 4A-2 扩展解析几何与共享 `ClipChain` 端到端 GPU 回归套件：
//! 1. 椭圆圆角（`rx != ry`）、不等宽实线边框、2-stop 渐变与椭圆圆角 2D 图像（零 `SparseStrips`）；
//! 2. 仿射旋转 / 斜切 / 镜像圆角与超椭圆卡片（含边框、渐变与不透明度离屏组平移）；
//! 3. 共享 GPU `ClipChain`（嵌套椭圆/超椭圆 `overflow: hidden` 裁切子矩形/文本/图像，零 `R8Unorm` 掩码，
//!    同角重合像素零双倍变暗接缝实测验证）；
//! 4. W3C CSS Borders 4 `corner-shape` / `superellipse(K)` 全链路（凸角 Tier-0 零条带 + `Rgba16Float`
//!    线性对等、凹角 `scoop`/`notch` + 对角内凸包防重叠缩放、`Scene::hit_test` 逐角命中一致与零资源泄漏）。

use std::sync::Arc;

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_render::zenui_gpu::{
    Extent3d, LiveResourceCounts, RenderDevice, TextureDescriptor, TextureFormat, TextureUsages,
    TextureViewDescriptor,
};
use zenui_render::{
    FontAsset, GpuContext, GpuRenderer, ImageAsset, ImageInfo, ImageRegistry, InteractionPaths,
    Point, RenderTargetConfig, Scene, SceneCache, SceneEnv, TextAssets, Viewport,
};
use zenui_test_support::TUFFY;

use super::context;

fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1) << 31;
    let exp = u32::from((bits >> 10) & 0x1f);
    let mant = u32::from(bits & 0x3ff);
    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127_u32 - 14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3ff;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | (0xff << 23) | (mant << 13)
    } else {
        sign | ((exp + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(f32_bits)
}

fn read_fp16_pixel(bytes: &[u8], bytes_per_row: u32, x: u32, y: u32) -> [f32; 4] {
    let off = (y * bytes_per_row + x * 8) as usize;
    [
        f16_bits_to_f32(u16::from_le_bytes([bytes[off], bytes[off + 1]])),
        f16_bits_to_f32(u16::from_le_bytes([bytes[off + 2], bytes[off + 3]])),
        f16_bits_to_f32(u16::from_le_bytes([bytes[off + 4], bytes[off + 5]])),
        f16_bits_to_f32(u16::from_le_bytes([bytes[off + 6], bytes[off + 7]])),
    ]
}

fn white_env() -> SceneEnv {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("bg");
    theme
        .set(
            TokenId::Color(ColorToken::Foreground),
            TokenValue::Color([0, 0, 0, 255]),
        )
        .expect("fg");
    SceneEnv::default().with_theme(theme)
}

fn tuffy_assets() -> TextAssets {
    TextAssets::new("Tuffy")
        .with_font(FontAsset::new(Arc::from(TUFFY)))
        .with_system_fallback(false)
}

fn render_rgba_with_stats(
    ctx: &GpuContext,
    scene: &Scene,
    w: u16,
    h: u16,
) -> (Vec<u8>, GpuRenderer) {
    let cfg = RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("cfg");
    let mut renderer = GpuRenderer::new(ctx, cfg);
    let dev = ctx.backend_device();
    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4a2 bgra target"),
            u32::from(w),
            u32::from(h),
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("target view");
    renderer.render_to_view(scene, view).expect("render");
    let rb = dev
        .readback_texture(
            tex,
            Extent3d::d2(u32::from(w), u32::from(h)),
            TextureFormat::Bgra8Unorm,
        )
        .expect("readback");
    dev.destroy_texture_view(view);
    dev.destroy_texture(tex);
    let mut rgba = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for y in 0..u32::from(h) {
        let row = &rb.bytes[(y * rb.bytes_per_row) as usize..][..usize::from(w) * 4];
        for px in row.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    (rgba, renderer)
}

fn px_rgba(rgba: &[u8], w: u16, x: u16, y: u16) -> [u8; 4] {
    let off = (usize::from(y) * usize::from(w) + usize::from(x)) * 4;
    [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]]
}

#[test]
fn stage4a2_elliptical_radii_unequal_solid_borders_gradient_and_image_stay_tier0_zero_strips() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    let asset = ImageAsset::from_pixels(
        ImageInfo::new(2, 2).expect("info"),
        vec![
            0, 200, 40, 255, 0, 200, 40, 255, // row 0
            0, 200, 40, 255, 0, 200, 40, 255, // row 1
        ],
    )
    .expect("solid green asset");
    let env = white_env().with_images(ImageRegistry::new().with("solid_green", asset));

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 320px; height: 120px; background-color: #ffffff; position: relative">
                <view
                    style="position: absolute; left: 10px; top: 10px; width: 90px; height: 90px; background-color: #ffeeee; border-top: 4px solid #0033cc; border-right: 2px solid #0033cc; border-bottom: 6px solid #0033cc; border-left: 12px solid #0033cc; border-radius: 32px 12px 24px 8px / 14px 26px 10px 20px"
                />
                <view
                    style="position: absolute; left: 115px; top: 10px; width: 90px; height: 90px; border-radius: 30px 10px 10px 30px / 12px 28px 28px 12px; background-image: linear-gradient(90deg, #ff0000 0%, #0000ff 100%)"
                />
                <image
                    name="solid_green"
                    style="position: absolute; left: 220px; top: 10px; width: 90px; height: 90px; object-fit: fill; border-radius: 34px 0px 0px 0px / 14px 0px 0px 0px"
                />
            </view>
        }
    })
    .expect("mount");

    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(320.0, 120.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let (rgba, renderer) = render_rgba_with_stats(&ctx, &sc, 320, 120);
    assert_eq!(
        renderer.last_sparse_strip_count(),
        0,
        "elliptical cards, unequal solid borders, elliptical gradients, and elliptical images must stay 100% Tier-0"
    );
    assert_eq!(renderer.last_clip_mask_slot_count(), 0);
    assert!(renderer.last_sdf_image_count() >= 1);

    // Card 1: left border is 12px wide while top border is 4px wide; elliptical TL corner (32x14) cuts (10+12, 10).
    assert_eq!(px_rgba(&rgba, 320, 22, 10), [255, 255, 255, 255]);
    assert_eq!(px_rgba(&rgba, 320, 16, 55), [0, 51, 204, 255]); // inside 12px left border
    assert_eq!(px_rgba(&rgba, 320, 55, 11), [0, 51, 204, 255]); // inside 4px top border
    assert_eq!(px_rgba(&rgba, 320, 55, 20), [255, 238, 238, 255]); // card interior

    // Card 2: elliptical gradient cuts outside (115+10, 10) and interpolates red->blue horizontally.
    assert_eq!(px_rgba(&rgba, 320, 125, 10), [255, 255, 255, 255]);
    let g_left = px_rgba(&rgba, 320, 120, 55);
    let g_right = px_rgba(&rgba, 320, 200, 55);
    assert!(g_left[0] > 200 && g_left[2] < 40, "left red: {g_left:?}");
    assert!(
        g_right[2] > 200 && g_right[0] < 40,
        "right blue: {g_right:?}"
    );

    // Card 3: elliptical rounded <img> (rx=34, ry=14 on TL) stays Tier-0 and cuts (220+16, 10) to white while painting solid green inside.
    assert_eq!(px_rgba(&rgba, 320, 236, 10), [255, 255, 255, 255]);
    assert_eq!(px_rgba(&rgba, 320, 222, 30), [0, 200, 40, 255]);
    assert_eq!(px_rgba(&rgba, 320, 305, 15), [0, 200, 40, 255]);

    drop(renderer);
    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a2_affine_rotated_and_skewed_cards_with_borders_gradients_and_opacity_group_zero_strips() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 360px; height: 140px; background-color: #ffffff; position: relative">
                <view
                    style="position: absolute; left: 25px; top: 30px; width: 70px; height: 70px; background-color: #cc2222; border: 4px solid #111111; border-radius: 16px; corner-shape: squircle; transform: rotate(22deg)"
                />
                <view
                    style="position: absolute; left: 145px; top: 30px; width: 76px; height: 70px; border-radius: 20px / 10px; background-image: linear-gradient(90deg, #ff0000 0%, #0000ff 100%); transform: skewX(18deg)"
                />
                <view style="position: absolute; left: 255px; top: 30px; width: 80px; height: 80px; opacity: 0.6">
                    <view
                        style="width: 70px; height: 70px; background-color: #0000ff; border-radius: 24px 0px 0px 0px; corner-shape: bevel; transform: scale(-1, 1)"
                    />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(360.0, 140.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let (rgba, renderer) = render_rgba_with_stats(&ctx, &sc, 360, 140);
    assert_eq!(
        renderer.last_sparse_strip_count(),
        0,
        "rotated/skewed/mirrored cards with borders, gradients, and opacity groups must stay 100% Tier-0"
    );
    assert_eq!(renderer.last_clip_mask_slot_count(), 0);
    assert!(renderer.last_sdf_instance_counts().0 >= 3);

    // 1. Rotated squircle card center (60, 65) is solid red; unrotated corner (26, 31) is outside and stays white.
    assert_eq!(px_rgba(&rgba, 360, 60, 65), [204, 34, 34, 255]);
    assert_eq!(px_rgba(&rgba, 360, 26, 31), [255, 255, 255, 255]);

    // 2. Skewed gradient card center (183, 65) has blended purple.
    let skew_mid = px_rgba(&rgba, 360, 183, 65);
    assert!(
        skew_mid[0] > 90 && skew_mid[2] > 90 && skew_mid[1] < 20,
        "skewed gradient center must blend red+blue, got {skew_mid:?}"
    );

    // 3. Mirrored bevel card inside opacity: 0.6 group:
    //    `scale(-1, 1)` mirrors the top-left 24px bevel to the top-right corner `(322, 33)`,
    //    while top-left `(258, 33)` is inside at 60% blue over white (~`[102, 102, 255]`).
    let mirrored_tl = px_rgba(&rgba, 360, 258, 33);
    let mirrored_tr = px_rgba(&rgba, 360, 322, 33);
    assert!(
        (i16::from(mirrored_tl[0]) - 102).abs() <= 2
            && (i16::from(mirrored_tl[1]) - 102).abs() <= 2
            && mirrored_tl[2] == 255,
        "mirrored non-beveled TL inside opacity:0.6 must be ~[102,102,255], got {mirrored_tl:?}"
    );
    assert_eq!(
        mirrored_tr,
        [255, 255, 255, 255],
        "scale(-1,1) must mirror the 24px TL bevel to TR and cleanly cut (322, 33) to white"
    );

    drop(renderer);
    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a2_shared_clip_chain_nested_rounded_overflow_zero_double_darkening_and_zero_clip_masks() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    // A: Unclipped reference squircle card at (16, 16), 88x64, rx=28, ry=16.
    let mut app_ref = Runtime::new();
    app_ref
        .mount(|| {
            view! {
                <view style="width: 240px; height: 100px; background-color: #ffffff; position: relative">
                    <view
                        style="position: absolute; left: 16px; top: 16px; width: 88px; height: 64px; background-color: #cc1122; border-radius: 28px / 16px; corner-shape: squircle"
                    />
                </view>
            }
        })
        .expect("mount ref");

    // B: Identical squircle card wrapped inside an identical `overflow: hidden` squircle parent
    //    (coinciding corner AA pixels MUST match reference with ZERO double-darkening!),
    //    plus a second rounded `overflow: hidden` container clipping a sharp child bar and text.
    let mut app_clipped = Runtime::new();
    app_clipped
        .mount(|| {
            view! {
                <view style="width: 240px; height: 100px; background-color: #ffffff; position: relative">
                    <view
                        style="position: absolute; left: 16px; top: 16px; width: 88px; height: 64px; overflow: hidden; border-radius: 28px / 16px; corner-shape: squircle"
                    >
                        <view
                            style="width: 88px; height: 64px; background-color: #cc1122; border-radius: 28px / 16px; corner-shape: squircle"
                        />
                    </view>
                    <view
                        style="position: absolute; left: 120px; top: 16px; width: 100px; height: 64px; overflow: hidden; border-radius: 24px / 18px; corner-shape: squircle; background-color: #eef2ff"
                    >
                        <view style="width: 100px; height: 20px; background-color: #1144cc" />
                        <text style="font-family: Tuffy; font-size: 16px; color: #111111">{"ClipChain OK"}</text>
                    </view>
                </view>
            }
        })
        .expect("mount clipped");

    let env = white_env();
    let mut cache_ref = SceneCache::with_text_assets(tuffy_assets()).expect("cache ref");
    let mut cache_clipped = SceneCache::with_text_assets(tuffy_assets()).expect("cache clipped");
    let sc_ref = Scene::build_cached(
        &app_ref.presentation().expect("snap ref"),
        Viewport::new(240.0, 100.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
        &mut cache_ref,
    )
    .expect("sc ref");
    let sc_clipped = Scene::build_cached(
        &app_clipped.presentation().expect("snap clipped"),
        Viewport::new(240.0, 100.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
        &mut cache_clipped,
    )
    .expect("sc clipped");

    let (rgba_ref, renderer_ref) = render_rgba_with_stats(&ctx, &sc_ref, 240, 100);
    let (rgba_clipped, renderer_clipped) = render_rgba_with_stats(&ctx, &sc_clipped, 240, 100);

    assert_eq!(
        renderer_clipped.last_sparse_strip_count(),
        0,
        "shared ClipChain must keep rounded overflow-clipped quads and text 100% in Tier-0"
    );
    assert_eq!(
        renderer_clipped.last_clip_mask_slot_count(),
        0,
        "shared ClipChain must allocate ZERO R8Unorm clip mask slots"
    );

    // Zero double-darkening check across the entire [14..106, 14..82] card region (including all AA corner pixels).
    let mut max_diff = 0_u8;
    let mut aa_pixels_checked = 0_u32;
    for y in 14..82_u16 {
        for x in 14..106_u16 {
            let pr = px_rgba(&rgba_ref, 240, x, y);
            let pc = px_rgba(&rgba_clipped, 240, x, y);
            if pr[0] > 204 && pr[0] < 255 {
                aa_pixels_checked += 1;
            }
            for ch in 0..4 {
                max_diff = max_diff.max(pr[ch].abs_diff(pc[ch]));
            }
        }
    }
    assert!(
        aa_pixels_checked >= 16,
        "squircle corner must have >= 16 anti-aliased transition pixels, got {aa_pixels_checked}"
    );
    assert!(
        max_diff <= 1,
        "coinciding child+parent ClipChain corner must have ZERO double-darkening (max_diff={max_diff})"
    );

    // Second container: top-left sharp child bar (width:100, height:20, blue) is clipped at (120+2, 16+2) to white,
    // while solid blue inside at (120+50, 16+10), and text draws dark pixels inside the box.
    assert_eq!(px_rgba(&rgba_clipped, 240, 122, 18), [255, 255, 255, 255]);
    assert_eq!(px_rgba(&rgba_clipped, 240, 170, 26), [17, 68, 204, 255]);
    let mut dark_text_pixels = 0_u32;
    for y in 36..72_u16 {
        for x in 124..216_u16 {
            let p = px_rgba(&rgba_clipped, 240, x, y);
            if p[0] < 80 && p[1] < 80 && p[2] < 80 {
                dark_text_pixels += 1;
            }
        }
    }
    assert!(
        dark_text_pixels >= 20,
        "text inside ClipChain rounded overflow must render visible glyphs (got {dark_text_pixels})"
    );

    drop((renderer_ref, renderer_clipped));
    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a2_corner_shape_w3c_convex_tier0_concave_overlap_hit_test_and_fp16_parity() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    // 1. Convex W3C `corner-shape` cards (`bevel`, `round`, `squircle`, `square`, `superellipse(1.5)`):
    //    must stay 100% Tier-0 (`last_sparse_strip_count == 0`), preserve strict diagonal progression,
    //    and match IEC 61966-2-1 linear light on `Rgba16Float`.
    let mut app_convex = Runtime::new();
    app_convex
        .mount(|| {
            view! {
                <view style="width: 440px; height: 100px; background-color: #ffffff; position: relative">
                    <view aria:label="Bevel" style="position: absolute; left: 10px; top: 10px; width: 72px; height: 72px; background-color: #8040c0; border-radius: 36px; corner-shape: bevel" />
                    <view aria:label="Round" style="position: absolute; left: 94px; top: 10px; width: 72px; height: 72px; background-color: #8040c0; border-radius: 36px; corner-shape: round" />
                    <view aria:label="Squircle" style="position: absolute; left: 178px; top: 10px; width: 72px; height: 72px; background-color: #8040c0; border-radius: 36px; corner-shape: squircle" />
                    <view aria:label="Square" style="position: absolute; left: 262px; top: 10px; width: 72px; height: 72px; background-color: #8040c0; border-radius: 36px; corner-shape: square" />
                    <view aria:label="Super15" style="position: absolute; left: 346px; top: 10px; width: 72px; height: 72px; background-color: #8040c0; border-radius: 36px; corner-shape: superellipse(1.5)" />
                </view>
            }
        })
        .expect("mount convex");
    let snap_convex = app_convex.presentation().expect("snap convex");
    let mut cache_convex = SceneCache::new();
    let sc_convex = Scene::build_cached(
        &snap_convex,
        Viewport::new(440.0, 100.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut cache_convex,
    )
    .expect("sc convex");

    let (rgba_convex, renderer_convex) = render_rgba_with_stats(&ctx, &sc_convex, 440, 100);
    assert_eq!(
        renderer_convex.last_sparse_strip_count(),
        0,
        "all convex W3C corner-shape values (bevel/round/squircle/square/superellipse(1.5)) must render 100% in Tier-0"
    );
    assert_eq!(renderer_convex.last_clip_mask_slot_count(), 0);

    // At diagonal offset (14, 14) inside TL 36x36 corner: bevel=outside, round=inside.
    // At diagonal offset (8, 8): round=outside, squircle=inside.
    // At diagonal offset (2, 2): squircle=outside, square=inside.
    assert_eq!(
        px_rgba(&rgba_convex, 440, 10 + 14, 10 + 14),
        [255, 255, 255, 255]
    );
    assert_eq!(
        px_rgba(&rgba_convex, 440, 94 + 14, 10 + 14),
        [128, 64, 192, 255]
    );
    assert_eq!(
        px_rgba(&rgba_convex, 440, 94 + 8, 10 + 8),
        [255, 255, 255, 255]
    );
    assert_eq!(
        px_rgba(&rgba_convex, 440, 178 + 8, 10 + 8),
        [128, 64, 192, 255]
    );
    assert_eq!(
        px_rgba(&rgba_convex, 440, 178 + 2, 10 + 2),
        [255, 255, 255, 255]
    );
    assert_eq!(
        px_rgba(&rgba_convex, 440, 262 + 2, 10 + 2),
        [128, 64, 192, 255]
    );
    assert_eq!(
        px_rgba(&rgba_convex, 440, 346 + 10, 10 + 10),
        [128, 64, 192, 255]
    );

    // Hit-test parity on bevel vs squircle corners.
    let bevel_id = snap_convex.find_label("Bevel").unwrap().id();
    let squircle_id = snap_convex.find_label("Squircle").unwrap().id();
    assert_ne!(
        sc_convex.hit_test(Point::new(10.0 + 14.0, 10.0 + 14.0)),
        Some(bevel_id),
        "hit_test outside bevel diagonal must miss Bevel"
    );
    assert_eq!(
        sc_convex.hit_test(Point::new(10.0 + 22.0, 10.0 + 22.0)),
        Some(bevel_id),
        "hit_test inside bevel diagonal must hit Bevel"
    );
    assert_eq!(
        sc_convex.hit_test(Point::new(178.0 + 8.0, 10.0 + 8.0)),
        Some(squircle_id),
        "hit_test inside squircle bulge must hit Squircle"
    );
    assert_ne!(
        sc_convex.hit_test(Point::new(178.0 + 2.0, 10.0 + 2.0)),
        Some(squircle_id),
        "hit_test outside squircle corner must miss Squircle"
    );

    // FP16 (`Rgba16Float`) parity on convex squircle (sRGB 128/64/192 -> linear `[0.2159, 0.0513, 0.5271, 1.0]`).
    let fp16_cfg = RenderTargetConfig::from_gpu_format(TextureFormat::Rgba16Float, 440, 100)
        .expect("fp16 cfg");
    let mut fp16_renderer = GpuRenderer::new(&ctx, fp16_cfg);
    let dev = ctx.backend_device();
    let fp16_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4a2 fp16 target"),
            440,
            100,
            TextureFormat::Rgba16Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("fp16 tex");
    let fp16_view = dev
        .create_texture_view(fp16_tex, &TextureViewDescriptor::default())
        .expect("fp16 view");
    fp16_renderer
        .render_to_view(&sc_convex, fp16_view)
        .expect("fp16 render");
    assert_eq!(fp16_renderer.last_sparse_strip_count(), 0);
    let fp16_rb = dev
        .readback_texture(fp16_tex, Extent3d::d2(440, 100), TextureFormat::Rgba16Float)
        .expect("fp16 readback");
    dev.destroy_texture_view(fp16_view);
    dev.destroy_texture(fp16_tex);
    let p_fp16 = read_fp16_pixel(&fp16_rb.bytes, fp16_rb.bytes_per_row, 178 + 36, 10 + 36);
    assert!(
        (p_fp16[0] - 0.2159).abs() < 0.01
            && (p_fp16[1] - 0.0513).abs() < 0.01
            && (p_fp16[2] - 0.5271).abs() < 0.01
            && (p_fp16[3] - 1.0).abs() < 0.01,
        "Rgba16Float squircle interior must match IEC 61966-2-1 linear RGB, got {p_fp16:?}"
    );
    drop((fp16_renderer, renderer_convex));

    // 2. Concave W3C `corner-shape` (`scoop`, `notch`, `superellipse(-2)`) + opposite-corner overlap clamp
    //    (`border-radius: 100px 0 100px 0` on 100x100 card): diagonal stays solid without self-intersection!
    let mut app_concave = Runtime::new();
    app_concave
        .mount(|| {
            view! {
                <view style="width: 340px; height: 120px; background-color: #ffffff; position: relative">
                    <view aria:label="Scoop" style="position: absolute; left: 10px; top: 10px; width: 100px; height: 100px; background-color: #0066cc; border-radius: 100px 0px 100px 0px; corner-shape: scoop" />
                    <view aria:label="Notch" style="position: absolute; left: 120px; top: 10px; width: 100px; height: 100px; background-color: #cc3300; border-radius: 100px 0px 100px 0px; corner-shape: notch" />
                    <view aria:label="SuperNeg2" style="position: absolute; left: 230px; top: 10px; width: 100px; height: 100px; background-color: #008844; border-radius: 40px; corner-shape: superellipse(-2)" />
                </view>
            }
        })
        .expect("mount concave");
    let snap_concave = app_concave.presentation().expect("snap concave");
    let mut cache_concave = SceneCache::new();
    let sc_concave = Scene::build_cached(
        &snap_concave,
        Viewport::new(340.0, 120.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut cache_concave,
    )
    .expect("sc concave");

    let (rgba_concave, renderer_concave) = render_rgba_with_stats(&ctx, &sc_concave, 340, 120);
    assert_eq!(
        px_rgba(&rgba_concave, 340, 10 + 12, 10 + 12),
        [255, 255, 255, 255]
    );
    assert_eq!(
        px_rgba(&rgba_concave, 340, 10 + 80, 10 + 20),
        [0, 102, 204, 255]
    );
    assert_eq!(
        px_rgba(&rgba_concave, 340, 10 + 20, 10 + 80),
        [0, 102, 204, 255]
    );
    assert_eq!(
        px_rgba(&rgba_concave, 340, 120 + 10, 10 + 10),
        [255, 255, 255, 255]
    );
    assert_eq!(
        px_rgba(&rgba_concave, 340, 120 + 85, 10 + 15),
        [204, 51, 0, 255]
    );
    assert_eq!(
        px_rgba(&rgba_concave, 340, 120 + 15, 10 + 85),
        [204, 51, 0, 255]
    );
    assert_eq!(
        px_rgba(&rgba_concave, 340, 230 + 15, 10 + 15),
        [255, 255, 255, 255]
    );
    assert_eq!(
        px_rgba(&rgba_concave, 340, 230 + 50, 10 + 50),
        [0, 136, 68, 255]
    );

    // Hit-test parity on concave scoop & notch.
    let scoop_id = snap_concave.find_label("Scoop").unwrap().id();
    let notch_id = snap_concave.find_label("Notch").unwrap().id();
    assert_ne!(
        sc_concave.hit_test(Point::new(10.0 + 12.0, 10.0 + 12.0)),
        Some(scoop_id)
    );
    assert_eq!(
        sc_concave.hit_test(Point::new(10.0 + 80.0, 10.0 + 20.0)),
        Some(scoop_id)
    );
    assert_ne!(
        sc_concave.hit_test(Point::new(120.0 + 10.0, 10.0 + 10.0)),
        Some(notch_id)
    );
    assert_eq!(
        sc_concave.hit_test(Point::new(120.0 + 85.0, 10.0 + 15.0)),
        Some(notch_id)
    );

    drop(renderer_concave);
    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a2_gl8_clip_chain_real_intersection_and_vertical_tangent_axis_parity() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    // 1. Non-dominating elliptical parent (`28/12`) + elliptical child (`12/28`):
    //    neither corner dominates the other, forcing real GPU `clip_chain_intersect_area_gl8`.
    let mut app_gl8 = Runtime::new();
    app_gl8
        .mount(|| {
            view! {
                <view style="width: 120px; height: 100px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 80px; overflow: hidden; border-radius: 28px / 12px">
                        <view style="width: 100px; height: 80px; background-color: #1155cc; border-radius: 12px / 28px" />
                    </view>
                </view>
            }
        })
        .expect("mount gl8");
    let snap_gl8 = app_gl8.presentation().expect("snap gl8");
    let mut cache_gl8 = SceneCache::new();
    let sc_gl8 = Scene::build_cached(
        &snap_gl8,
        Viewport::new(120.0, 100.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut cache_gl8,
    )
    .expect("sc gl8");
    let (rgba_gl8, r_gl8) = render_rgba_with_stats(&ctx, &sc_gl8, 120, 100);
    assert_eq!(r_gl8.last_sparse_strip_count(), 0);
    assert_eq!(r_gl8.last_clip_mask_slot_count(), 0);
    // Pixel `(23, 10)` (`x_rel ∈ [13, 14], y_rel ∈ [0, 1]`) is strictly inside child's `12/28`
    // corner (`x_rel > 12`) yet strictly outside parent's `28/12` ellipse (`0.5^2 + (11/12)^2 > 1`).
    assert_eq!(px_rgba(&rgba_gl8, 120, 23, 10), [255, 255, 255, 255]);
    // Symmetrically `(10, 23)` (`x_rel ∈ [0, 1], y_rel ∈ [13, 14]`) is inside parent's `28/12`
    // corner yet strictly outside child's `12/28` ellipse.
    assert_eq!(px_rgba(&rgba_gl8, 120, 10, 23), [255, 255, 255, 255]);
    // Pixel `(22, 22)` (`x_rel = 12, y_rel = 12`) is strictly inside both ellipses -> solid blue!
    assert_eq!(px_rgba(&rgba_gl8, 120, 22, 22), [17, 85, 204, 255]);
    // Numerically pin the actual dual-corner GL8 intersection region `[10..22, 10..22]` where
    // both `28/12` and `12/28` curves overlap (`clip_chain_intersect_area_gl8`), verifying
    // partial-coverage pixels against a 16x16 supersampled analytical intersection integral.
    let mut partial_gl8_pixels = 0usize;
    let mut max_gl8_err = 0i32;
    for y in 10..22u16 {
        for x in 10..22u16 {
            let mut inside = 0u32;
            for sy in 0..16u32 {
                let fy = f64::from(y) - 10.0 + (f64::from(sy) + 0.5) / 16.0;
                for sx in 0..16u32 {
                    let fx = f64::from(x) - 10.0 + (f64::from(sx) + 0.5) / 16.0;
                    let u1 = ((28.0 - fx) / 28.0).max(0.0);
                    let v1 = ((12.0 - fy) / 12.0).max(0.0);
                    let u2 = ((12.0 - fx) / 12.0).max(0.0);
                    let v2 = ((28.0 - fy) / 28.0).max(0.0);
                    if u1 * u1 + v1 * v1 <= 1.0 && u2 * u2 + v2 * v2 <= 1.0 {
                        inside += 1;
                    }
                }
            }
            let cov = f64::from(inside) / 256.0;
            if cov > 0.05 && cov < 0.95 {
                partial_gl8_pixels += 1;
            }
            let exp_r = (255.0 * (1.0 - cov) + 17.0 * cov).round() as i32;
            let got_r = i32::from(px_rgba(&rgba_gl8, 120, x, y)[0]);
            max_gl8_err = max_gl8_err.max((got_r - exp_r).abs());
        }
    }
    assert!(
        partial_gl8_pixels >= 8,
        "expected >= 8 partial-coverage dual-corner GL8 pixels, got {partial_gl8_pixels}"
    );
    assert!(
        max_gl8_err <= 2,
        "dual-corner GL8 intersection exceeded 2 LSB against analytic integral (max_err={max_gl8_err})"
    );
    drop(r_gl8);

    // 1b. Distant non-cutting interior parent corner (`TL=100` on `[0..200, 0..200]`) must NOT
    //     hijack the scan axis of a child's vertical-tangent `squircle` corner (`BL=100` on
    //     `[99..199, 0..105]`), preserving `<= 1 LSB` parity at `(99, 38)`.
    let mut app_axis_clipped = Runtime::new();
    app_axis_clipped
        .mount(|| {
            view! {
                <view style="width: 210px; height: 210px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; overflow: hidden; border-radius: 100px 0px 0px 0px">
                        <view style="position: absolute; left: 99px; top: 0px; width: 100px; height: 105px; border-radius: 0px 0px 0px 100px; corner-shape: squircle; background-color: #000000" />
                    </view>
                </view>
            }
        })
        .expect("mount axis clipped");
    let mut app_axis_ref = Runtime::new();
    app_axis_ref
        .mount(|| {
            view! {
                <view style="width: 210px; height: 210px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; overflow: hidden">
                        <view style="position: absolute; left: 99px; top: 0px; width: 100px; height: 105px; border-radius: 0px 0px 0px 100px; corner-shape: squircle; background-color: #000000" />
                    </view>
                </view>
            }
        })
        .expect("mount axis ref");
    let snap_ac = app_axis_clipped.presentation().expect("snap ac");
    let snap_ar = app_axis_ref.presentation().expect("snap ar");
    let mut c_ac = SceneCache::new();
    let mut c_ar = SceneCache::new();
    let sc_ac = Scene::build_cached(
        &snap_ac,
        Viewport::new(210.0, 210.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_ac,
    )
    .expect("sc ac");
    let sc_ar = Scene::build_cached(
        &snap_ar,
        Viewport::new(210.0, 210.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_ar,
    )
    .expect("sc ar");
    let (rgba_ac, rac) = render_rgba_with_stats(&ctx, &sc_ac, 210, 210);
    let (rgba_ar, rar) = render_rgba_with_stats(&ctx, &sc_ar, 210, 210);
    assert_eq!(rac.last_sparse_strip_count(), 0);
    assert_eq!(rac.last_clip_mask_slot_count(), 0);
    let mut max_axis_err = 0i32;
    for y in 6..58u16 {
        for x in 98..103u16 {
            let pc = px_rgba(&rgba_ac, 210, x, y);
            let pr = px_rgba(&rgba_ar, 210, x, y);
            for ch in 0..4 {
                max_axis_err = max_axis_err.max((i32::from(pc[ch]) - i32::from(pr[ch])).abs());
            }
        }
    }
    assert!(
        max_axis_err <= 1,
        "distant non-cutting parent corner hijacked child squircle vertical-tangent scan axis (max_err={max_axis_err})"
    );
    drop((rac, rar));

    // 2. Bordered rounded child (`400x400`, `border: 2px solid`, `border-radius: 200px`) inside a
    //    non-pruned rounded `overflow: hidden` parent (`[0, 150, 500, 500]`, `border-radius: 20px 0 0 0`):
    //    vertical-tangent border pixels `(397, 191)` and `(397, 192)` must match unclipped reference within 1 LSB.
    let mut app_clipped = Runtime::new();
    app_clipped
        .mount(|| {
            view! {
                <view style="width: 420px; height: 420px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 150px; width: 420px; height: 270px; overflow: hidden; border-radius: 20px 0px 0px 0px">
                        <view style="position: absolute; left: 0px; top: -150px; width: 400px; height: 400px; border: 2px solid #ff0000; border-radius: 200px; background-color: #ffffff" />
                    </view>
                </view>
            }
        })
        .expect("mount clipped");
    let mut app_ref = Runtime::new();
    app_ref
        .mount(|| {
            view! {
                <view style="width: 420px; height: 420px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 150px; width: 420px; height: 270px; overflow: hidden">
                        <view style="position: absolute; left: 0px; top: -150px; width: 400px; height: 400px; border: 2px solid #ff0000; border-radius: 200px; background-color: #ffffff" />
                    </view>
                </view>
            }
        })
        .expect("mount ref");
    let snap_c = app_clipped.presentation().expect("snap c");
    let snap_r = app_ref.presentation().expect("snap r");
    let mut c_c = SceneCache::new();
    let mut c_r = SceneCache::new();
    let sc_c = Scene::build_cached(
        &snap_c,
        Viewport::new(420.0, 420.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_c,
    )
    .expect("sc c");
    let sc_r = Scene::build_cached(
        &snap_r,
        Viewport::new(420.0, 420.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_r,
    )
    .expect("sc r");
    let (rgba_c, rc) = render_rgba_with_stats(&ctx, &sc_c, 420, 420);
    let (rgba_r, rr) = render_rgba_with_stats(&ctx, &sc_r, 420, 420);
    assert_eq!(rc.last_sparse_strip_count(), 0);
    assert_eq!(rc.last_clip_mask_slot_count(), 0);
    let mut max_diff = 0i32;
    for y in 180..220u16 {
        for x in 394..401u16 {
            let pc = px_rgba(&rgba_c, 420, x, y);
            let pr = px_rgba(&rgba_r, 420, x, y);
            for ch in 0..4 {
                max_diff = max_diff.max((i32::from(pc[ch]) - i32::from(pr[ch])).abs());
            }
        }
    }
    assert!(
        max_diff <= 1,
        "vertical-tangent bordered arc under non-pruned ClipChain must match unclipped ref (<= 1 LSB), got {max_diff}"
    );
    drop((rc, rr));
    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a2_affine_zero_double_darkening_coincident_clip_and_fractional_dpi() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    // 1. Mirrored (`scale(-1, 1)`) and 180deg-rotated rounded cards inside identical rounded
    //    `overflow: hidden` parents prune cleanly to Tier-0 with 0 LSB difference vs unclipped reference.
    let mut app_clipped = Runtime::new();
    app_clipped
        .mount(|| {
            view! {
                <view style="width: 240px; height: 120px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 100px; overflow: hidden; border-radius: 24px">
                        <view style="width: 100px; height: 100px; background-color: #cc1122; border-radius: 24px; transform: scale(-1, 1)" />
                    </view>
                    <view style="position: absolute; left: 130px; top: 10px; width: 100px; height: 100px; overflow: hidden; border-radius: 24px">
                        <view style="width: 100px; height: 100px; background-color: #1166cc; border-radius: 24px; transform: rotate(180deg)" />
                    </view>
                </view>
            }
        })
        .expect("mount affine clipped");
    let mut app_unclipped = Runtime::new();
    app_unclipped
        .mount(|| {
            view! {
                <view style="width: 240px; height: 120px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 100px; background-color: #cc1122; border-radius: 24px; transform: scale(-1, 1)" />
                    <view style="position: absolute; left: 130px; top: 10px; width: 100px; height: 100px; background-color: #1166cc; border-radius: 24px; transform: rotate(180deg)" />
                </view>
            }
        })
        .expect("mount affine unclipped");
    let snap_ac = app_clipped.presentation().expect("snap ac");
    let snap_au = app_unclipped.presentation().expect("snap au");
    let mut c_ac = SceneCache::new();
    let mut c_au = SceneCache::new();
    let sc_ac = Scene::build_cached(
        &snap_ac,
        Viewport::new(240.0, 120.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_ac,
    )
    .expect("sc ac");
    let sc_au = Scene::build_cached(
        &snap_au,
        Viewport::new(240.0, 120.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_au,
    )
    .expect("sc au");
    let (rgba_ac, rac) = render_rgba_with_stats(&ctx, &sc_ac, 240, 120);
    let (rgba_au, rau) = render_rgba_with_stats(&ctx, &sc_au, 240, 120);
    assert_eq!(rac.last_sparse_strip_count(), 0);
    assert_eq!(rac.last_clip_mask_slot_count(), 0);
    let mut max_diff = 0i32;
    for (a, b) in rgba_ac.iter().zip(rgba_au.iter()) {
        max_diff = max_diff.max((i32::from(*a) - i32::from(*b)).abs());
    }
    assert_eq!(
        max_diff, 0,
        "coincident mirrored/180deg affine cards must have 0 LSB double-darkening"
    );
    drop((rac, rau));

    // 2. Fractional DPI (1.5x) `scale(-1, 1)` card flush with `overflow: hidden` at `left: 7px` (`clip_rect.x = 10.5`):
    //    perimeter pixel at physical x=10 (`[10..11]`) has exact 0.5 coverage -> G/B ≈ 128 over white, NOT 191!
    let mut app_frac = Runtime::new();
    app_frac
        .mount(|| {
            view! {
                <view style="width: 80px; height: 60px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 7px; top: 7px; width: 40px; height: 40px; overflow: hidden">
                        <view style="width: 40px; height: 40px; background-color: #ff0000; transform: scale(-1, 1)" />
                    </view>
                </view>
            }
        })
        .expect("mount frac");
    let snap_f = app_frac.presentation().expect("snap f");
    let mut c_f = SceneCache::new();
    let sc_f = Scene::build_cached(
        &snap_f,
        Viewport::new(80.0, 60.0, 1.5).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_f,
    )
    .expect("sc f");
    let (rgba_f, rf) = render_rgba_with_stats(&ctx, &sc_f, 120, 90);
    assert_eq!(rf.last_sparse_strip_count(), 0);
    let edge_px = px_rgba(&rgba_f, 120, 10, 40);
    assert!(
        edge_px[0] == 255 && (126..=130).contains(&edge_px[1]) && (126..=130).contains(&edge_px[2]),
        "fractional-DPI affine straight edge must have exact 0.5 coverage (G/B≈128, zero double-darkening), got {edge_px:?}"
    );
    drop(rf);

    // 3. Rotated `25deg` card crossing an ancestor rounded `overflow: hidden` corner cleanly falls back
    //    to Tier-1 exact set intersection (no leak outside parent corner, solid interior).
    let mut app_rot_clip = Runtime::new();
    app_rot_clip
        .mount(|| {
            view! {
                <view style="width: 120px; height: 120px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 100px; overflow: hidden; border-radius: 30px">
                        <view style="width: 100px; height: 100px; background-color: #008844; transform: rotate(25deg)" />
                    </view>
                </view>
            }
        })
        .expect("mount rot clip");
    let snap_rc = app_rot_clip.presentation().expect("snap rc");
    let mut c_rc = SceneCache::new();
    let sc_rc = Scene::build_cached(
        &snap_rc,
        Viewport::new(120.0, 120.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_rc,
    )
    .expect("sc rc");
    let (rgba_rc, rrc) = render_rgba_with_stats(&ctx, &sc_rc, 120, 120);
    assert_eq!(px_rgba(&rgba_rc, 120, 12, 12), [255, 255, 255, 255]);
    assert_eq!(px_rgba(&rgba_rc, 120, 60, 60), [0, 136, 68, 255]);
    drop(rrc);
    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a2_squircle_asymmetric_inset_containment_and_dashed_dotted_corner_shape() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    // 1. Asymmetric `squircle` insets on BOTH Tier-1 (`fill_border_ring` unequal colored borders)
    //    and Tier-0 (`background-clip: content-box` with `padding-top: 4px`):
    //    zero red pixels may ever leak outside the outer squircle curve.
    let mut app_inset = Runtime::new();
    app_inset
        .mount(|| {
            view! {
                <view style="width: 440px; height: 420px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 200px; height: 400px; border-radius: 100px / 200px; corner-shape: squircle; border-left: 55px solid #ff0000; border-right: 1px solid #0000ff" />
                    <view style="position: absolute; left: 230px; top: 10px; width: 200px; height: 200px; border-radius: 100px; corner-shape: squircle; padding-top: 4px; background-color: #ff0000; background-clip: content-box" />
                </view>
            }
        })
        .expect("mount inset");
    let snap_in = app_inset.presentation().expect("snap in");
    let mut c_in = SceneCache::new();
    let sc_in = Scene::build_cached(
        &snap_in,
        Viewport::new(440.0, 420.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_in,
    )
    .expect("sc in");
    let (rgba_in, r_in) = render_rgba_with_stats(&ctx, &sc_in, 440, 420);
    // Outer TL squircle of card 1 (`[10..210, 10..410]`, rx=100, ry=200): at x=10+55=65, y_out ≈ 12.08 -> y=10 must stay pure white!
    assert_eq!(px_rgba(&rgba_in, 440, 65, 10), [255, 255, 255, 255]);
    assert_eq!(px_rgba(&rgba_in, 440, 66, 10), [255, 255, 255, 255]);
    // Card 1 solid left border interior must be solid red.
    assert_eq!(px_rgba(&rgba_in, 440, 35, 210), [255, 0, 0, 255]);
    // Outer TL squircle of card 2 (`[230..430, 10..210]`, r=100): `(230, 10+97)` is outside `(x=0, y=97 < 100)`?
    // At x=230.5 (`u=0.995`), `y_out = 10 + 100*(1 - (1 - 0.995^4)^0.25) ≈ 10 + 62.6`, so `(230, 50)` is strictly outside!
    assert_eq!(px_rgba(&rgba_in, 440, 230, 50), [255, 255, 255, 255]);
    // Card 2 interior must be solid red.
    assert_eq!(px_rgba(&rgba_in, 440, 330, 110), [255, 0, 0, 255]);
    drop(r_in);

    // 2. Dashed & dotted borders + dashed outline with non-round `corner-shape` (`bevel`, `squircle`):
    //    corner dashes/dots must follow the true corner-shape curve (non-zero dark ink inside the corner band).
    let mut app_dash = Runtime::new();
    app_dash
        .mount(|| {
            view! {
                <view style="width: 440px; height: 140px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 100px; border: 4px dashed #000000; border-radius: 30px; corner-shape: bevel" />
                    <view style="position: absolute; left: 120px; top: 10px; width: 100px; height: 100px; border: 4px dotted #000000; border-radius: 30px; corner-shape: bevel" />
                    <view style="position: absolute; left: 230px; top: 10px; width: 100px; height: 100px; border: 4px dashed #000000; border-radius: 30px; corner-shape: squircle" />
                    <view style="position: absolute; left: 344px; top: 14px; width: 88px; height: 88px; border-radius: 26px; corner-shape: bevel; outline: 4px dashed #000000; outline-offset: 2px" />
                </view>
            }
        })
        .expect("mount dash");
    let snap_d = app_dash.presentation().expect("snap d");
    let mut c_d = SceneCache::new();
    let sc_d = Scene::build_cached(
        &snap_d,
        Viewport::new(440.0, 140.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_d,
    )
    .expect("sc d");
    let (rgba_d, r_d) = render_rgba_with_stats(&ctx, &sc_d, 440, 140);
    // Count dark pixels in the TL bevel diagonal region (`x_rel + y_rel ∈ [29, 37]`, `x_rel ∈ [4, 26]`) for each card.
    let count_dark_bevel_tl = |ox: u16, oy: u16| -> usize {
        let mut n = 0usize;
        for dy in 4..27u16 {
            for dx in 4..27u16 {
                let sum = dx + dy;
                if (28..=38).contains(&sum) && px_rgba(&rgba_d, 440, ox + dx, oy + dy)[0] < 128 {
                    n += 1;
                }
            }
        }
        n
    };
    assert!(
        count_dark_bevel_tl(10, 10) >= 20,
        "dashed bevel TL corner must have visible dash ink along bevel diagonal (not clipped away)"
    );
    assert!(
        count_dark_bevel_tl(120, 10) >= 12,
        "dotted bevel TL corner must have visible dot ink along bevel diagonal"
    );
    assert!(
        count_dark_bevel_tl(338, 8) >= 20,
        "dashed bevel outline TL corner must have visible dash ink along bevel diagonal"
    );
    // Squircle TL corner (`[230..330, 10..110]`, r=30): dark ink must appear in the corner quadrant `[4..26, 4..26]`.
    let mut squircle_dark = 0usize;
    for dy in 2..26u16 {
        for dx in 2..26u16 {
            if px_rgba(&rgba_d, 440, 230 + dx, 10 + dy)[0] < 128 {
                squircle_dark += 1;
            }
        }
    }
    assert!(
        squircle_dark >= 20,
        "dashed squircle TL corner must have visible dash ink along squircle arc"
    );
    drop(r_d);
    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a2_clamped_bevel_outer_containment_affine_large_corner_and_monotone_superellipse() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    // 1. Overlap-clamped `bevel` dashed border + `padding-box` background (`100x200` TL=100/200,
    //    `200x40` BL=200/40, explicit `box-sizing: border-box`): post-inset `clamp_overlap` must
    //    NEVER leak border or bg ink outside the element's outer bevel boundary.
    let mut app_bevel = Runtime::new();
    app_bevel
        .mount(|| {
            view! {
                <view style="width: 340px; height: 220px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 200px; box-sizing: border-box; border: 10px dashed #000000; border-radius: 100px 0px 0px 0px / 200px 0px 0px 0px; corner-shape: bevel; background-color: #ff0000; background-clip: padding-box" />
                    <view style="position: absolute; left: 125px; top: 10px; width: 200px; height: 40px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 0px 0px 0px 200px / 0px 0px 0px 40px; corner-shape: bevel" />
                </view>
            }
        })
        .expect("mount bevel clamp");
    let snap_b = app_bevel.presentation().expect("snap bevel");
    let mut c_b = SceneCache::new();
    let sc_b = Scene::build_cached(
        &snap_b,
        Viewport::new(340.0, 220.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_b,
    )
    .expect("sc bevel");
    let (rgba_b, rb) = render_rgba_with_stats(&ctx, &sc_b, 340, 220);
    // Card 1 (`[10..110, 10..210]`): outer bevel line `(x-10)/100 + (y-10)/200 = 1`.
    // Every pixel strictly outside (`sum < 0.96`) must remain pure white.
    for &(dx, dy) in &[(50u16, 92u16), (10, 174), (85, 12), (25, 140)] {
        assert_eq!(
            px_rgba(&rgba_b, 340, 10 + dx, 10 + dy),
            [255, 255, 255, 255],
            "overlap-clamped bevel dashed/padding-box leaked outside outer curve at local ({dx},{dy})"
        );
    }
    // Card 2 (`[125..325, 10..50]`): BL bevel line `y_rel = x_rel / 5`; `(100, 23)` is 3.3 px outside outer.
    assert_eq!(
        px_rgba(&rgba_b, 340, 125 + 100, 10 + 23),
        [255, 255, 255, 255],
        "overlap-clamped BL bevel dashed border leaked outside outer curve at local (100,23)"
    );
    drop(rb);

    // 2. Overlap-clamped rotated border (`100x30` border-box, `border-radius: 20px 20px 0 0`,
    //    `border-bottom: 16px solid #ff0000`, `rotate(25deg)`): `ih = 14 < 20` triggers overlap clamp,
    //    so `sdf_quad_affine` must roll back atomically to Tier-1 (`fill_border_ring` with outer clip)
    //    and match the exact 16x16 supersampled analytical oracle (zero border erasure on the seam).
    let mut app_rot = Runtime::new();
    app_rot
        .mount(|| {
            view! {
                <view style="width: 180px; height: 140px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 40px; top: 55px; width: 100px; height: 30px; box-sizing: border-box; border-radius: 20px 20px 0px 0px; border-bottom: 16px solid #ff0000; transform: rotate(25deg)" />
                </view>
            }
        })
        .expect("mount rot");
    let snap_rot = app_rot.presentation().expect("snap rot");
    let mut c_rot = SceneCache::new();
    let sc_rot = Scene::build_cached(
        &snap_rot,
        Viewport::new(180.0, 140.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_rot,
    )
    .expect("sc rot");
    let (rgba_rot, r_rot) = render_rgba_with_stats(&ctx, &sc_rot, 180, 140);
    assert!(
        r_rot.last_sparse_strip_count() > 0,
        "overlap-clamped rotated border must roll back atomically from sdf_quad_affine to Tier-1"
    );
    let ang = -25.0_f64.to_radians();
    let (sin_a, cos_a) = ang.sin_cos();
    let in_rrect_top = |lx: f64, ly: f64, w: f64, h: f64, r: f64| -> bool {
        if lx < 0.0 || lx > w || ly < 0.0 || ly > h {
            return false;
        }
        if lx < r && ly < r {
            let dx = r - lx;
            let dy = r - ly;
            return dx * dx + dy * dy <= r * r;
        }
        if lx > w - r && ly < r {
            let dx = lx - (w - r);
            let dy = r - ly;
            return dx * dx + dy * dy <= r * r;
        }
        true
    };
    let mut interior_seam_pixels = 0usize;
    let mut corner_seam_pixels = 0usize;
    let mut max_interior_seam_err = 0i32;
    let mut max_corner_seam_err = 0i32;
    for y in 20..120u16 {
        for x in 20..160u16 {
            let mut n_inner = 0u32;
            let mut n_red = 0u32;
            for sy in 0..16u32 {
                let py = f64::from(y) + (f64::from(sy) + 0.5) / 16.0 - 70.0;
                for sx in 0..16u32 {
                    let px = f64::from(x) + (f64::from(sx) + 0.5) / 16.0 - 90.0;
                    let lx = px * cos_a - py * sin_a + 50.0;
                    let ly = px * sin_a + py * cos_a + 15.0;
                    let in_o = in_rrect_top(lx, ly, 100.0, 30.0, 20.0);
                    let in_i = in_rrect_top(lx, ly, 100.0, 14.0, 14.0);
                    if in_o && in_i {
                        n_inner += 1;
                    } else if in_o {
                        n_red += 1;
                    }
                }
            }
            let got = px_rgba(&rgba_rot, 180, x, y);
            if n_red == 0 && n_inner == 0 {
                // Strictly outside outer: verify zero border protrusion (only allow 1px AA halo).
                let px_c = f64::from(x) + 0.5 - 90.0;
                let py_c = f64::from(y) + 0.5 - 70.0;
                let lx_c = px_c * cos_a - py_c * sin_a + 50.0;
                let ly_c = px_c * sin_a + py_c * cos_a + 15.0;
                if lx_c < -1.5 || lx_c > 101.5 || ly_c < -1.5 || ly_c > 31.5 {
                    assert_eq!(got, [255, 255, 255, 255]);
                }
            } else if n_red > 0 && n_inner > 0 && n_red + n_inner == 256 {
                interior_seam_pixels += 1;
                let exp_gb = ((1.0 - f64::from(n_red) / 256.0) * 255.0).round() as i32;
                max_interior_seam_err =
                    max_interior_seam_err.max((i32::from(got[1]) - exp_gb).abs());
            } else if n_red > 0 && n_inner > 0 {
                // Corner seam pixel straddling both `outer` arc and `y_local = 14`:
                // previously `sdf_quad_affine` erased border ink down to `< 0.33 * cov_ring`
                // (`0.072 vs 0.223`, `-38.6 LSB`); verify Tier-1 rollback preserves border coverage.
                corner_seam_pixels += 1;
                let cov_outer = f64::from(n_red + n_inner) / 256.0;
                let cov_ring = f64::from(n_red) / 256.0;
                let got_cov = 1.0 - f64::from(got[1]) / 255.0;
                if cov_outer > 0.5
                    && cov_ring > 0.15
                    && (got_cov < cov_ring * 0.65 || got_cov > cov_ring + 0.15)
                {
                    max_corner_seam_err = max_corner_seam_err
                        .max(((got_cov - cov_ring).abs() * 255.0).round() as i32);
                }
            }
        }
    }
    assert!(
        interior_seam_pixels >= 40 && corner_seam_pixels >= 2,
        "expected >= 40 interior and >= 2 corner rotated seam pixels, got {interior_seam_pixels}/{corner_seam_pixels}"
    );
    assert!(
        max_interior_seam_err <= 2,
        "overlap-clamped rotated border interior seam exceeded 2 LSB (err={max_interior_seam_err})"
    );
    assert_eq!(
        max_corner_seam_err, 0,
        "overlap-clamped rotated border corner seam erased or overshot border ink (err={max_corner_seam_err})"
    );
    drop(r_rot);

    // 2b. Axis-flipped `scale(-1, 1)` overlap-clamped border (`100x30`, `border-radius: 20px 20px 0 0`,
    //     `border-bottom: 15.5px solid #ff0000`): previously `sdf_quad_affine` completely erased
    //     border ink at local `(4, 14)` -> screen `(95, 14)` (`cov_ring = 0.0` vs exact `0.149`).
    let mut app_flip_clamp = Runtime::new();
    app_flip_clamp
        .mount(|| {
            view! {
                <view style="width: 100px; height: 30px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 100px; height: 30px; box-sizing: border-box; border-radius: 20px 20px 0px 0px; border-bottom: 15.5px solid #ff0000; transform: scale(-1, 1)" />
                </view>
            }
        })
        .expect("mount flip clamp");
    let snap_fc = app_flip_clamp.presentation().expect("snap fc");
    let mut c_fc = SceneCache::new();
    let sc_fc = Scene::build_cached(
        &snap_fc,
        Viewport::new(100.0, 30.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_fc,
    )
    .expect("sc fc");
    let (rgba_fc, r_fc) = render_rgba_with_stats(&ctx, &sc_fc, 100, 30);
    assert!(
        r_fc.last_sparse_strip_count() > 0,
        "scale(-1, 1) overlap-clamped border must roll back atomically to Tier-1"
    );
    // At screen `(95, 14)` (= local `(4, 14)`), inner height is `14.5`, so exact `cov_ring = 0.5` (`G ≈ 128`).
    let px_seam = px_rgba(&rgba_fc, 100, 95, 14);
    assert!(
        px_seam[0] == 255 && px_seam[1] <= 150,
        "scale(-1, 1) overlap-clamped border erased ink at screen (95,14): got {px_seam:?}"
    );
    drop(r_fc);

    // 3. Single large corner (`rx = 180 > W/2 = 100`, `ry = 100`, surviving `clamp_overlap(200, 100)`
    //    unmodified!) on affine `scale(-1, 1)` `squircle` card: must stay on Tier-0
    //    (`last_sparse_strip_count() == 0`), exercise genuine AA curve pixels (`partial_aa >= 8`),
    //    and match the horizontally mirrored unflipped Tier-0 card within `<= 1 LSB`.
    let mut app_flip = Runtime::new();
    app_flip
        .mount(|| {
            view! {
                <view style="width: 200px; height: 100px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 100px; border-radius: 180px 0px 0px 0px / 100px 0px 0px 0px; corner-shape: squircle; background-color: #000000; transform: scale(-1, 1)" />
                </view>
            }
        })
        .expect("mount flip");
    let mut app_unflip = Runtime::new();
    app_unflip
        .mount(|| {
            view! {
                <view style="width: 200px; height: 100px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 100px; border-radius: 180px 0px 0px 0px / 100px 0px 0px 0px; corner-shape: squircle; background-color: #000000" />
                </view>
            }
        })
        .expect("mount unflip");
    let snap_fl = app_flip.presentation().expect("snap fl");
    let snap_uf = app_unflip.presentation().expect("snap uf");
    let mut c_fl = SceneCache::new();
    let mut c_uf = SceneCache::new();
    let sc_fl = Scene::build_cached(
        &snap_fl,
        Viewport::new(200.0, 100.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_fl,
    )
    .expect("sc fl");
    let sc_uf = Scene::build_cached(
        &snap_uf,
        Viewport::new(200.0, 100.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_uf,
    )
    .expect("sc uf");
    let (rgba_fl, r_fl) = render_rgba_with_stats(&ctx, &sc_fl, 200, 100);
    let (rgba_uf, r_uf) = render_rgba_with_stats(&ctx, &sc_uf, 200, 100);
    assert_eq!(r_fl.last_sparse_strip_count(), 0);
    assert_eq!(r_uf.last_sparse_strip_count(), 0);
    let mut max_flip_diff = 0i32;
    let mut partial_aa_pixels = 0usize;
    for y in 0..20u16 {
        for lx in 60..180u16 {
            let sx = 199 - lx;
            let pf = px_rgba(&rgba_fl, 200, sx, y);
            let pu = px_rgba(&rgba_uf, 200, lx, y);
            if pu[0] > 5 && pu[0] < 250 {
                partial_aa_pixels += 1;
            }
            for ch in 0..4 {
                max_flip_diff = max_flip_diff.max((i32::from(pf[ch]) - i32::from(pu[ch])).abs());
            }
        }
    }
    assert!(
        partial_aa_pixels >= 20,
        "expected >= 20 curved AA pixels in local x=60..180 (r=180 > W/2), got {partial_aa_pixels}"
    );
    assert!(
        max_flip_diff <= 1,
        "affine single large corner (`rx = 180 > W/2`) scan-axis diverged from unflipped ref (max_diff={max_flip_diff})"
    );
    drop((r_fl, r_uf));

    // 4. High-exponent `superellipse(6)` (`p = 64`, Tier-1): must have ZERO out-of-box bulge
    //    outside `[20..220, 20..220]`.
    let mut app_se6 = Runtime::new();
    app_se6
        .mount(|| {
            view! {
                <view style="width: 240px; height: 240px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 20px; top: 20px; width: 200px; height: 200px; border-radius: 100px; corner-shape: superellipse(6); background-color: #ff0000" />
                </view>
            }
        })
        .expect("mount se6");
    let snap_se6 = app_se6.presentation().expect("snap se6");
    let mut c_se6 = SceneCache::new();
    let sc_se6 = Scene::build_cached(
        &snap_se6,
        Viewport::new(240.0, 240.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_se6,
    )
    .expect("sc se6");
    let (rgba_se6, r_se6) = render_rgba_with_stats(&ctx, &sc_se6, 240, 240);
    for x in 20..220u16 {
        assert_eq!(px_rgba(&rgba_se6, 240, x, 19), [255, 255, 255, 255]);
        assert_eq!(px_rgba(&rgba_se6, 240, x, 220), [255, 255, 255, 255]);
    }
    for y in 20..220u16 {
        assert_eq!(px_rgba(&rgba_se6, 240, 19, y), [255, 255, 255, 255]);
        assert_eq!(px_rgba(&rgba_se6, 240, 220, y), [255, 255, 255, 255]);
    }
    drop(r_se6);

    // 5. `se_eval_unit` `< 1e-4` snap alignment: `superellipse(0.9993)` (`p = 1.99903`, `r = 4096`)
    //    must NOT falsely snap to `p = 2` and drop active `ClipChain` clipping at `(30, 30)`.
    let mut app_snap = Runtime::new();
    app_snap
        .mount(|| {
            view! {
                <view style="width: 64px; height: 64px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: -1350px; top: -1000px; width: 8192px; height: 8192px; overflow: hidden; border-radius: 4096px; corner-shape: superellipse(0.9993)">
                        <view style="width: 8192px; height: 8192px; background-color: #000000" />
                    </view>
                </view>
            }
        })
        .expect("mount snap");
    let snap_sn = app_snap.presentation().expect("snap sn");
    let mut c_sn = SceneCache::new();
    let sc_sn = Scene::build_cached(
        &snap_sn,
        Viewport::new(64.0, 64.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_sn,
    )
    .expect("sc sn");
    let (rgba_sn, r_sn) = render_rgba_with_stats(&ctx, &sc_sn, 64, 64);
    assert_eq!(r_sn.last_sparse_strip_count(), 0);
    let px_sn = px_rgba(&rgba_sn, 64, 30, 30);
    assert!(
        (95..=130).contains(&px_sn[0]),
        "superellipse(0.9993) r=4096 ClipChain pixel (30,30) expected ~112 gray, got {px_sn:?}"
    );
    drop(r_sn);

    // 6. Narrow-hole uniform dashed `squircle` & `square` (`180x41`, `border: 20px dashed`):
    //    straight-edge stroke must stay at width `w` so top dashes NEVER bleed across the 1px hole
    //    into opposite bottom empty dash gaps at `(150, 21)`.
    let mut app_narrow_dash = Runtime::new();
    app_narrow_dash
        .mount(|| {
            view! {
                <view style="width: 200px; height: 110px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 180px; height: 41px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px; corner-shape: squircle" />
                    <view style="position: absolute; left: 0px; top: 55px; width: 180px; height: 42px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 10px; corner-shape: square; transform: scale(-1, 1)" />
                </view>
            }
        })
        .expect("mount narrow dash");
    let snap_dash = app_narrow_dash.presentation().expect("snap dash");
    let mut cache_dash = SceneCache::new();
    let sc_dash = Scene::build_cached(
        &snap_dash,
        Viewport::new(200.0, 110.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut cache_dash,
    )
    .expect("sc dash");
    let (rgba_dash, r_dash) = render_rgba_with_stats(&ctx, &sc_dash, 200, 110);
    assert_eq!(
        px_rgba(&rgba_dash, 200, 150, 21),
        [255, 255, 255, 255],
        "uniform dashed squircle bled across 1px hole into bottom dash gap at (150,21)"
    );
    assert_eq!(
        px_rgba(&rgba_dash, 200, 29, 55 + 22),
        [255, 255, 255, 255],
        "uniform dashed square bled across 2px hole into bottom dash gap"
    );
    drop(r_dash);

    // 7. `SharpOffset` shadow clipped by `squircle` ancestor (`[0..200, 0..200]`, `r=100`, child
    //    `[78..-10]` `100x100` `r=20` with `box-shadow: -6px -2px 0 0 #000`): pixel `(79, 0)` must
    //    consult `clip_chain_nodes` for scan axis (`exact cov = 0.9558`, gray `≈ 11`, `<= 1 LSB`).
    let mut app_sh = Runtime::new();
    app_sh
        .mount(|| {
            view! {
                <view style="width: 200px; height: 120px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; overflow: hidden; border-radius: 100px; corner-shape: squircle">
                        <view style="position: absolute; left: 78px; top: -10px; width: 100px; height: 100px; border-radius: 20px; box-shadow: -6px -2px 0px 0px #000000" />
                    </view>
                </view>
            }
        })
        .expect("mount sharp offset");
    let snap_sh = app_sh.presentation().expect("snap sh");
    let mut c_sh = SceneCache::new();
    let sc_sh = Scene::build_cached(
        &snap_sh,
        Viewport::new(200.0, 120.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_sh,
    )
    .expect("sc sh");
    let (rgba_sh, r_sh) = render_rgba_with_stats(&ctx, &sc_sh, 200, 120);
    assert_eq!(r_sh.last_sparse_strip_count(), 0);
    let px_sh = px_rgba(&rgba_sh, 200, 79, 0);
    let exp_sh = ((1.0 - 0.955_766_f64) * 255.0).round() as i32;
    assert!(
        (i32::from(px_sh[0]) - exp_sh).abs() <= 1,
        "SharpOffset shadow under squircle ClipChain at (79,0) expected {exp_sh} (+/- 1), got {px_sh:?}"
    );
    drop(r_sh);

    // 8. Placeholder `<image>` with overlap-clamped `bevel` (`100x20`, `TL=100/20`, `bevel` at 2x DPR):
    //    `emit_image_foreground` must roll back to Tier-1 so the diagonal `palette.border` is NOT erased.
    let mut app_img_ph = Runtime::new();
    app_img_ph
        .mount(|| {
            view! {
                <view style="width: 120px; height: 40px; background-color: #ffffff; position: relative">
                    <image style="position: absolute; left: 10px; top: 10px; width: 100px; height: 20px; border-radius: 100px 0px 0px 0px / 20px 0px 0px 0px; corner-shape: bevel" />
                </view>
            }
        })
        .expect("mount placeholder bevel");
    let snap_ip = app_img_ph.presentation().expect("snap ip");
    let mut c_ip = SceneCache::new();
    let sc_ip = Scene::build_cached(
        &snap_ip,
        Viewport::new(120.0, 40.0, 2.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_ip,
    )
    .expect("sc ip");
    let (rgba_ip, r_ip) = render_rgba_with_stats(&ctx, &sc_ip, 240, 80);
    assert!(
        r_ip.last_sparse_strip_count() > 0,
        "overlap-clamped bevel placeholder <image> must roll back atomically to Tier-1"
    );
    let ctrl_px = px_rgba(&rgba_ip, 240, 20 + 160, 20 + 30);
    let diag_border_visible = (95..=115u16).any(|dx| {
        let p = px_rgba(&rgba_ip, 240, 20 + dx, 20 + 20);
        p[0] < ctrl_px[0].saturating_sub(8)
    });
    assert!(
        diag_border_visible,
        "overlap-clamped bevel placeholder <image> diagonal border was erased (ctrl={ctrl_px:?})"
    );
    drop(r_ip);

    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}
