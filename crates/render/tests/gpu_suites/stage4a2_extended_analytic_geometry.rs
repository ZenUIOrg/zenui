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
