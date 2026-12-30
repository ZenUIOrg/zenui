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

    // 尖角斜切阈值对齐回归：`597×597 w=50 r_tr=477` 在 BR 尖角处 `ph = 149.99994 ∈ (dash_len - seam_eps, dash_len)`，
    // Tier-0 与 Tier-1A 共享同一 `seam_eps = min(1e-4, 0.01 * w)` 判据，BR 外角 `25×25` 块零翻转。
    {
        let run_br_miter = |force_tier1: bool| -> (Vec<u8>, u32) {
            let mut app = Runtime::new();
            if force_tier1 {
                app.mount(|| {
                    view! {
                        <view style="width: 100px; height: 100px; background-color: #ffffff; position: relative; overflow: hidden">
                            <view style="position: absolute; left: -500px; top: -500px; width: 597px; height: 597px; box-sizing: border-box; border: 50px dashed #000000; border-radius: 0px 477px 0px 0px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        </view>
                    }
                })
                .expect("mount br miter tier1");
            } else {
                app.mount(|| {
                    view! {
                        <view style="width: 100px; height: 100px; background-color: #ffffff; position: relative; overflow: hidden">
                            <view style="position: absolute; left: -500px; top: -500px; width: 597px; height: 597px; box-sizing: border-box; border: 50px dashed #000000; border-radius: 0px 477px 0px 0px" />
                        </view>
                    }
                })
                .expect("mount br miter tier0");
            }
            let snap = app.presentation().expect("snap br");
            let mut cache = SceneCache::new();
            let sc = Scene::build_cached(
                &snap,
                Viewport::new(100.0, 100.0, 1.0).expect("vp"),
                &white_env(),
                &InteractionPaths::default(),
                &mut cache,
            )
            .expect("sc br");
            let (rgba, r) = render_rgba_with_stats(&ctx, &sc, 100, 100);
            (rgba, r.last_sparse_strip_count())
        };
        let (t0, s0) = run_br_miter(false);
        let (t1, s1) = run_br_miter(true);
        assert_eq!(s0, 0, "597x597 BR miter regression must stay Tier-0 SDF");
        assert!(s1 > 0);
        // 右直边接近 BR 尖角处为实线黑 `(0, 0)`，外角 `25×25` 块中心 `(84, 84)` 为纯白 `(255, 255)`。
        assert_eq!((t0[(50 * 100 + 72) * 4], t1[(50 * 100 + 72) * 4]), (0, 0));
        assert_eq!(
            (t0[(84 * 100 + 84) * 4], t1[(84 * 100 + 84) * 4]),
            (255, 255)
        );
        let flips = (0..100usize).fold(0usize, |acc, y| {
            acc + (0..100usize)
                .filter(|&x| t0[(y * 100 + x) * 4].abs_diff(t1[(y * 100 + x) * 4]) >= 128)
                .count()
        });
        assert_eq!(flips, 0, "BR sharp-miter threshold must have 0 flips");
    }

    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[path = "stage4a2_edge_regressions.rs"]
mod edge_regressions;
