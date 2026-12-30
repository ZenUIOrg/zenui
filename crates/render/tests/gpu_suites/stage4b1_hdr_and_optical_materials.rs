//! Stage 4B-1 回归验收测试：双轨宽色域/HDR/EDR/PQ 输出 Pass、FP16 混合奇偶性、
//! `HdrOverlayEligibility` 视觉层切片不变量与现代光学材质引擎（相位锁定连续 Dual Kawase /
//! Progressive Blur / Liquid Glass / Acrylic / Mica）。

use zenui::prelude::*;
use zenui_presentation::{PresentationSnapshot, SnapshotNode};
use zenui_render::zenui_gpu::{
    ClearColor, CommandRecorder, Extent3d, LiveResourceCounts, Origin3d, OutputColorTransformMode,
    RectU32, RenderDevice, SubpixelLayout, SurfaceAlphaMode, SurfaceConfig, TextureCopyOrigin,
    TextureDataLayout, TextureDescriptor, TextureFormat, TextureId, TextureUsages,
    TextureViewDescriptor, WindowColorTrack, WindowsColorMode,
};
use zenui_render::{
    GpuRenderer, HdrOverlayCandidate, HdrOverlayDecision, HdrOverlayRejection, OpticalMaterialSpec,
    OutputPassParams, RenderTargetConfig, Scene, Viewport, VisualSlice, build_phase_locked_pyramid,
    kawase_level_plan, optical_safe_gutter_px,
};

use super::context;

fn upload_tex<D: RenderDevice>(
    dev: &D,
    texture: TextureId,
    data: &[u8],
    bytes_per_row: u32,
    w: u32,
    h: u32,
) {
    dev.write_texture_region(
        TextureCopyOrigin {
            texture,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        data,
        TextureDataLayout {
            offset: 0,
            bytes_per_row,
            rows_per_image: Some(h),
        },
        Extent3d::d2(w, h),
    )
    .expect("upload tex");
}

/// IEEE-754 binary16 -> f32 解码（用于 `Rgba16Float` 读回精确数值断言）。
fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1);
    let exp = u32::from((bits >> 10) & 0x1F);
    let mant = u32::from(bits & 0x03FF);
    let out = if exp == 0 {
        if mant == 0 {
            sign << 31
        } else {
            let mut m = mant;
            let mut e = -14i32;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            (sign << 31) | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        (sign << 31) | (0xFF << 23) | (mant << 13)
    } else {
        (sign << 31) | ((exp + 112) << 23) | (mant << 13)
    };
    f32::from_bits(out)
}

/// f32 -> IEEE-754 binary16 编码（用于构造 `Rgba16Float` 离屏测试源纹理）。
fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32 - 127;
    let mant = bits & 0x007F_FFFF;
    if exp > 15 {
        return sign | 0x7C00;
    }
    if exp < -14 {
        let shift = -14 - exp;
        if shift > 10 {
            return sign;
        }
        let sub = (0x0080_0000 | mant) >> (shift + 13);
        return sign | (sub as u16);
    }
    let h_exp = ((exp + 15) as u16) << 10;
    let h_mant = ((mant + 0x1000) >> 13) as u16;
    sign | (h_exp + h_mant)
}

fn pack_rgba16f(rgba: [f32; 4]) -> [u8; 8] {
    let mut out = [0u8; 8];
    for (i, c) in rgba.into_iter().enumerate() {
        out[i * 2..i * 2 + 2].copy_from_slice(&f32_to_f16(c).to_le_bytes());
    }
    out
}

fn unpack_rgba16f(bytes: &[u8]) -> [f32; 4] {
    [
        f16_to_f32(u16::from_le_bytes([bytes[0], bytes[1]])),
        f16_to_f32(u16::from_le_bytes([bytes[2], bytes[3]])),
        f16_to_f32(u16::from_le_bytes([bytes[4], bytes[5]])),
        f16_to_f32(u16::from_le_bytes([bytes[6], bytes[7]])),
    ]
}

fn unpack_rgb10a2(word: u32) -> [f32; 4] {
    [
        (word & 0x3FF) as f32 / 1023.0,
        ((word >> 10) & 0x3FF) as f32 / 1023.0,
        ((word >> 20) & 0x3FF) as f32 / 1023.0,
        ((word >> 30) & 0x3) as f32 / 3.0,
    ]
}

fn cpu_pq_st2084(y_norm: f32) -> f32 {
    let y = y_norm.clamp(0.0, 1.0);
    if y <= 0.0 {
        return 0.0;
    }
    let m1 = 0.159_301_75_f32;
    let m2 = 78.84375_f32;
    let c1 = 0.835_937_5_f32;
    let c2 = 18.851_563_f32;
    let c3 = 18.6875_f32;
    let ym1 = y.powf(m1);
    ((c1 + c2 * ym1) / (1.0 + c3 * ym1))
        .clamp(0.0, 1.0)
        .powf(m2)
}

#[test]
fn stage4b1_output_pass_all_modes_and_partial_r_cur_load_invariance() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let w = 32u32;
    let h = 32u32;

    // 构造包含 SDR 半透明、Display P3 负通道广色域红、以及 HDR 4.0 高光的 FP16 源纹理。
    let patch_sdr_alpha = [0.5_f32, 0.25, 0.125, 0.5];
    let patch_p3_red = [1.2249_f32, -0.0420, -0.0196, 1.0];
    let patch_hdr_peak = [4.0_f32, 2.0, 1.0, 1.0];
    let patch_sdr_white = [1.0_f32, 1.0, 1.0, 1.0];

    let mut src_bytes = vec![0u8; (w * h * 8) as usize];
    for y in 0..h {
        for x in 0..w {
            let px = match (x < 16, y < 16) {
                (true, true) => patch_sdr_alpha,
                (false, true) => patch_p3_red,
                (true, false) => patch_hdr_peak,
                (false, false) => patch_sdr_white,
            };
            let off = ((y * w + x) * 8) as usize;
            src_bytes[off..off + 8].copy_from_slice(&pack_rgba16f(px));
        }
    }

    let src_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4b1 output pass src"),
            w,
            h,
            TextureFormat::Rgba16Float,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("src tex");
    upload_tex(&dev, src_tex, &src_bytes, w * 8, w, h);
    let src_view = dev
        .create_texture_view(src_tex, &TextureViewDescriptor::default())
        .expect("src view");

    let mut renderer = GpuRenderer::new(
        &ctx,
        RenderTargetConfig::new(TextureFormat::Rgba16Float, w as u16, h as u16).expect("cfg"),
    );

    // 1. Identity（WCG-SDR / SDR 下 `LinearScRgb` 恒等输出，绝不放大中灰）+ WindowsHdrScRgb（`.rgb * (nits/80)` 且 `.a` 不动）+ MacOsLinearEdr（`1->1` + C¹ 软肩）。
    let dst_fp16 = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4b1 output pass dst fp16"),
            w,
            h,
            TextureFormat::Rgba16Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
        ))
        .expect("dst fp16");
    let dst_fp16_view = dev
        .create_texture_view(dst_fp16, &TextureViewDescriptor::default())
        .expect("dst fp16 view");

    // 1a. Identity
    {
        let mut rec = dev.create_command_recorder(Some("output identity"));
        renderer.encode_output_pass(
            &mut rec,
            src_view,
            dst_fp16_view,
            TextureFormat::Rgba16Float,
            w,
            h,
            OutputPassParams {
                mode: OutputColorTransformMode::Identity,
                sdr_white_level_nits: 240.0,
                max_nits_or_edr_headroom: 1.0,
            },
            &[],
            false,
        );
        dev.submit(dev.finish_recorder(rec))
            .expect("submit identity");
        renderer.clear_post_ephemeral_bgs();
        let rb = ctx
            .readback_texture(dst_fp16, Extent3d::d2(w, h), TextureFormat::Rgba16Float)
            .expect("rb identity");
        let bpr = rb.bytes_per_row as usize;
        let got = unpack_rgba16f(&rb.bytes[4 * bpr + 4 * 8..4 * bpr + 4 * 8 + 8]);
        for c in 0..4 {
            assert!(
                (got[c] - patch_sdr_alpha[c]).abs() < 2e-3,
                "Identity mode must not scale SDR channels or alpha: got={got:?}"
            );
        }
        let got_p3 = unpack_rgba16f(&rb.bytes[4 * bpr + 20 * 8..4 * bpr + 20 * 8 + 8]);
        assert!(
            got_p3[1] < -0.03 && got_p3[0] > 1.2,
            "Identity mode must preserve extended wide-gamut negative/over-1 channels: got={got_p3:?}"
        );
    }

    // 1b. WindowsHdrScRgb (`sdr_white_level_nits = 240.0` => `rgb * 3.0`, `a` untouched!)
    {
        let mut rec = dev.create_command_recorder(Some("output windows hdr scrgb"));
        renderer.encode_output_pass(
            &mut rec,
            src_view,
            dst_fp16_view,
            TextureFormat::Rgba16Float,
            w,
            h,
            OutputPassParams {
                mode: OutputColorTransformMode::WindowsHdrScRgb,
                sdr_white_level_nits: 240.0,
                max_nits_or_edr_headroom: 1.0,
            },
            &[],
            false,
        );
        dev.submit(dev.finish_recorder(rec)).expect("submit scrgb");
        renderer.clear_post_ephemeral_bgs();
        let rb = ctx
            .readback_texture(dst_fp16, Extent3d::d2(w, h), TextureFormat::Rgba16Float)
            .expect("rb scrgb");
        let bpr = rb.bytes_per_row as usize;
        let got = unpack_rgba16f(&rb.bytes[4 * bpr + 4 * 8..4 * bpr + 4 * 8 + 8]);
        assert!(
            (got[0] - 1.5).abs() < 5e-3,
            "R must scale by 240/80=3: {got:?}"
        );
        assert!((got[1] - 0.75).abs() < 5e-3, "G must scale by 3: {got:?}");
        assert!((got[2] - 0.375).abs() < 5e-3, "B must scale by 3: {got:?}");
        assert!(
            (got[3] - 0.5).abs() < 2e-3,
            "WindowsHdrScRgb must NEVER scale alpha: {got:?}"
        );
    }

    // 1c. MacOsLinearEdr (`edr_headroom = 2.0`: SDR `<= 1.0` untouched; HDR peak `4.0 -> 1.75`)
    {
        let mut rec = dev.create_command_recorder(Some("output macos edr"));
        renderer.encode_output_pass(
            &mut rec,
            src_view,
            dst_fp16_view,
            TextureFormat::Rgba16Float,
            w,
            h,
            OutputPassParams {
                mode: OutputColorTransformMode::MacOsLinearEdr,
                sdr_white_level_nits: 80.0,
                max_nits_or_edr_headroom: 2.0,
            },
            &[],
            false,
        );
        dev.submit(dev.finish_recorder(rec)).expect("submit edr");
        renderer.clear_post_ephemeral_bgs();
        let rb = ctx
            .readback_texture(dst_fp16, Extent3d::d2(w, h), TextureFormat::Rgba16Float)
            .expect("rb edr");
        let bpr = rb.bytes_per_row as usize;
        let got_white = unpack_rgba16f(&rb.bytes[20 * bpr + 20 * 8..20 * bpr + 20 * 8 + 8]);
        for c in 0..4 {
            assert!(
                (got_white[c] - 1.0).abs() < 2e-3,
                "EDR must keep SDR white 1.0 -> 1.0: {got_white:?}"
            );
        }
        let got_hdr = unpack_rgba16f(&rb.bytes[20 * bpr + 4 * 8..20 * bpr + 4 * 8 + 8]);
        // `peak = 4.0`, `headroom = 2.0`, `mapped = 1 + 1*(3/4) = 1.75`, ratio = `1.75 / 4.0 = 0.4375`.
        assert!(
            (got_hdr[0] - 1.75).abs() < 0.01 && (got_hdr[1] - 0.875).abs() < 0.01,
            "EDR soft shoulder must map peak 4.0 -> 1.75 preserving chroma ratio: {got_hdr:?}"
        );
    }

    // 1d. Partial `R_cur` `LoadOp::Load` invariance: 写入前铺满哨兵色，仅对 `[8..24, 8..24]` 跑输出 Pass，
    //     断言区域外 100% 像素零改写、区域内精确转换！
    {
        let sentinel = [0.125_f32, 0.75, 0.875, 1.0];
        let mut init_bytes = vec![0u8; (w * h * 8) as usize];
        let packed_s = pack_rgba16f(sentinel);
        for chunk in init_bytes.as_chunks_mut::<8>().0 {
            chunk.copy_from_slice(&packed_s);
        }
        upload_tex(&dev, dst_fp16, &init_bytes, w * 8, w, h);
        let mut rec = dev.create_command_recorder(Some("output partial r_cur"));
        renderer.encode_output_pass(
            &mut rec,
            src_view,
            dst_fp16_view,
            TextureFormat::Rgba16Float,
            w,
            h,
            OutputPassParams {
                mode: OutputColorTransformMode::WindowsHdrScRgb,
                sdr_white_level_nits: 160.0,
                max_nits_or_edr_headroom: 1.0,
            },
            &[RectU32::new(8, 8, 16, 16)],
            true,
        );
        dev.submit(dev.finish_recorder(rec))
            .expect("submit partial");
        renderer.clear_post_ephemeral_bgs();
        let rb = ctx
            .readback_texture(dst_fp16, Extent3d::d2(w, h), TextureFormat::Rgba16Float)
            .expect("rb partial");
        let bpr = rb.bytes_per_row as usize;
        for y in 0..h {
            for x in 0..w {
                let off = (y as usize) * bpr + (x as usize) * 8;
                let got = unpack_rgba16f(&rb.bytes[off..off + 8]);
                if (8..24).contains(&x) && (8..24).contains(&y) {
                    if x < 16 && y < 16 {
                        assert!(
                            (got[0] - 1.0).abs() < 5e-3 && (got[3] - 0.5).abs() < 5e-3,
                            "inside R_cur ({x},{y}) must be transformed: {got:?}"
                        );
                    }
                } else {
                    assert_eq!(
                        &rb.bytes[off..off + 8],
                        &packed_s,
                        "outside R_cur ({x},{y}) MUST remain bit-exact untouched"
                    );
                }
            }
        }
    }

    // 2. WindowsPqBt2020 (`Rgb10a2Unorm`): 校验 BT.709->BT.2020 保留 P3 负通道、精确 ST 2084 PQ OETF 与 `.a == 1.0`。
    let dst_pq = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4b1 output pass dst pq"),
            w,
            h,
            TextureFormat::Rgb10a2Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("dst pq");
    let dst_pq_view = dev
        .create_texture_view(dst_pq, &TextureViewDescriptor::default())
        .expect("dst pq view");
    {
        let sdr_nits = 200.0_f32;
        let mut rec = dev.create_command_recorder(Some("output pq bt2020"));
        renderer.encode_output_pass(
            &mut rec,
            src_view,
            dst_pq_view,
            TextureFormat::Rgb10a2Unorm,
            w,
            h,
            OutputPassParams {
                mode: OutputColorTransformMode::WindowsPqBt2020,
                sdr_white_level_nits: sdr_nits,
                max_nits_or_edr_headroom: 10_000.0,
            },
            &[],
            true,
        );
        dev.submit(dev.finish_recorder(rec)).expect("submit pq");
        renderer.clear_post_ephemeral_bgs();
        let rb = ctx
            .readback_texture(dst_pq, Extent3d::d2(w, h), TextureFormat::Rgb10a2Unorm)
            .expect("rb pq");
        let bpr = rb.bytes_per_row as usize;
        // SDR white (1,1,1) -> 200 nits -> `PQ(0.02) ≈ 0.5807`
        let off_w = 20 * bpr + 20 * 4;
        let pq_white = unpack_rgb10a2(u32::from_le_bytes(
            rb.bytes[off_w..off_w + 4].try_into().unwrap(),
        ));
        let expected_white = cpu_pq_st2084(sdr_nits / 10_000.0);
        for (c, &ch) in pq_white.iter().enumerate().take(3) {
            assert!(
                (ch - expected_white).abs() < 0.005,
                "PQ SDR white ch {c}: got={ch} expected={expected_white}",
            );
        }
        assert_eq!(pq_white[3], 1.0, "PqBt2020 alpha must be forced opaque 1.0");

        // Display P3 Red `[1.2249, -0.0420, -0.0196]`: BT.709->BT.2020 yields `r2020 ≈ 0.7538` (higher than clamped `[1,0,0] -> 0.6274`!).
        let off_p3 = 4 * bpr + 20 * 4;
        let pq_p3 = unpack_rgb10a2(u32::from_le_bytes(
            rb.bytes[off_p3..off_p3 + 4].try_into().unwrap(),
        ));
        let r2020_exact = 0.627_403_9 * patch_p3_red[0]
            + 0.329_283 * patch_p3_red[1]
            + 0.043_313_1 * patch_p3_red[2];
        let expected_p3_r = cpu_pq_st2084((r2020_exact * sdr_nits) / 10_000.0);
        let clamped_srgb_r = cpu_pq_st2084((0.627_403_9 * sdr_nits) / 10_000.0);
        assert!(
            (pq_p3[0] - expected_p3_r).abs() < 0.005 && pq_p3[0] > clamped_srgb_r + 0.01,
            "PqBt2020 must preserve P3 negative channels before matrix conversion: got={} expected={expected_p3_r} clamped_srgb={clamped_srgb_r}",
            pq_p3[0]
        );
    }

    // 3. SrgbFallback (`Bgra8Unorm`): 校验线性 0.5 + alpha 0.5 -> straight 1.0 -> sRGB 1.0 -> premul 0.5 (~128).
    let dst_srgb = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4b1 output pass dst srgb"),
            w,
            h,
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("dst srgb");
    let dst_srgb_view = dev
        .create_texture_view(dst_srgb, &TextureViewDescriptor::default())
        .expect("dst srgb view");
    {
        let mut rec = dev.create_command_recorder(Some("output srgb fallback"));
        renderer.encode_output_pass(
            &mut rec,
            src_view,
            dst_srgb_view,
            TextureFormat::Bgra8Unorm,
            w,
            h,
            OutputPassParams {
                mode: OutputColorTransformMode::SrgbFallback,
                sdr_white_level_nits: 80.0,
                max_nits_or_edr_headroom: 1.0,
            },
            &[],
            false,
        );
        dev.submit(dev.finish_recorder(rec)).expect("submit srgb");
        renderer.clear_post_ephemeral_bgs();
        let rb = ctx
            .readback_texture(dst_srgb, Extent3d::d2(w, h), TextureFormat::Bgra8Unorm)
            .expect("rb srgb");
        let bpr = rb.bytes_per_row as usize;
        let px = &rb.bytes[4 * bpr + 4 * 4..4 * bpr + 4 * 4 + 4];
        // BGRA: straight = (1.0, 0.5, 0.25) -> sRGB ≈ (1.0, 0.735, 0.537) -> * 0.5 ≈ (128, 94, 68, 128)
        assert!(
            (i32::from(px[2]) - 128).abs() <= 2,
            "R sRGB fallback: {px:?}"
        );
        assert!(
            (i32::from(px[1]) - 94).abs() <= 2,
            "G sRGB fallback: {px:?}"
        );
        assert!(
            (i32::from(px[0]) - 68).abs() <= 2,
            "B sRGB fallback: {px:?}"
        );
        assert!(
            (i32::from(px[3]) - 128).abs() <= 2,
            "A sRGB fallback: {px:?}"
        );
    }

    // 4. `SurfaceConfig::resolve_for_track` 联动 `OutputPassParams::from_surface_config` 端到端一致性。
    let cfg_wcg = SurfaceConfig::resolve_for_track(
        WindowColorTrack::LinearExtendedFp16 {
            prefer_pq_bt2020: false,
        },
        w,
        h,
        SurfaceAlphaMode::Opaque,
        WindowsColorMode::WideColorGamutSdr,
        240.0,
        1.0,
        SubpixelLayout::Unknown,
        3,
        zenui_render::zenui_gpu::ColorSpaceSupportFlags::LEGACY_SRGB8
            | zenui_render::zenui_gpu::ColorSpaceSupportFlags::LINEAR_SC_RGB,
    );
    assert_eq!(
        OutputPassParams::from_surface_config(&cfg_wcg).mode,
        OutputColorTransformMode::Identity
    );

    drop(renderer);
    dev.destroy_texture_view(dst_srgb_view);
    dev.destroy_texture(dst_srgb);
    dev.destroy_texture_view(dst_pq_view);
    dev.destroy_texture(dst_pq);
    dev.destroy_texture_view(dst_fp16_view);
    dev.destroy_texture(dst_fp16);
    dev.destroy_texture_view(src_view);
    dev.destroy_texture(src_tex);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn stage4b1_fp16_compose_plus_gradient_and_plus_lighter_parity() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let w = 160u16;
    let h = 120u16;

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 160px; height: 120px; background: #000000; position: relative">
                <view style="position: absolute; left: 0px; top: 0px; width: 160px; height: 50px; background: linear-gradient(90deg, #ff0000, #00ff00, #0000ff)" />
                <view style="position: absolute; left: 10px; top: 60px; width: 100px; height: 50px; background: rgba(200, 120, 80, 0.8)" />
                <view style="position: absolute; left: 40px; top: 60px; width: 100px; height: 50px; background: rgba(200, 180, 160, 0.8); mix-blend-mode: plus-lighter" />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("presentation");
    let scene = Scene::build(
        &snap,
        Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp"),
    )
    .expect("scene");

    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4b1 fp16 compose plus"),
            u32::from(w),
            u32::from(h),
            TextureFormat::Rgba16Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("fp16 tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("fp16 view");

    let mut renderer = GpuRenderer::new(
        &ctx,
        RenderTargetConfig::new(TextureFormat::Rgba16Float, w, h).expect("cfg"),
    );
    renderer.render_to_view(&scene, view).expect("render fp16");
    let rb = ctx
        .readback_texture(
            tex,
            Extent3d::d2(u32::from(w), u32::from(h)),
            TextureFormat::Rgba16Float,
        )
        .expect("rb fp16");
    let bpr = rb.bytes_per_row as usize;

    // 1. 渐变区（内部经 `Compose::Plus` 共享边反走样）：左红中绿右蓝且无接缝黑线、alpha 恒为 1.0。
    let grad_left = unpack_rgba16f(&rb.bytes[25 * bpr + 4 * 8..25 * bpr + 4 * 8 + 8]);
    let grad_mid = unpack_rgba16f(&rb.bytes[25 * bpr + 80 * 8..25 * bpr + 80 * 8 + 8]);
    let grad_right = unpack_rgba16f(&rb.bytes[25 * bpr + 155 * 8..25 * bpr + 155 * 8 + 8]);
    assert!(
        grad_left[0] > 0.8 && grad_left[3] > 0.99,
        "grad left: {grad_left:?}"
    );
    assert!(
        grad_mid[1] > 0.8 && grad_mid[3] > 0.99,
        "grad mid: {grad_mid:?}"
    );
    assert!(
        grad_right[2] > 0.8 && grad_right[3] > 0.99,
        "grad right: {grad_right:?}"
    );
    for x in 0..u32::from(w) {
        let off = 25 * bpr + (x as usize) * 8;
        let px = unpack_rgba16f(&rb.bytes[off..off + 8]);
        assert!(
            px[0] + px[1] + px[2] > 0.15 && px[3] <= 1.01,
            "gradient seam or alpha overflow at x={x}: {px:?}"
        );
    }

    // 2. `plus-lighter` 重叠区（x=70, y=85）：FP16 下通道必须夹紧至 `<= 1.0`（与 8-bit `PlusLighter` 语义等价）。
    let overlap = unpack_rgba16f(&rb.bytes[85 * bpr + 70 * 8..85 * bpr + 70 * 8 + 8]);
    let single_left = unpack_rgba16f(&rb.bytes[85 * bpr + 20 * 8..85 * bpr + 20 * 8 + 8]);
    assert!(
        overlap[0] > single_left[0] + 0.1 && overlap[0] <= 1.01 && overlap[3] <= 1.01,
        "FP16 plus-lighter must additively brighten and clamp <= 1.0: overlap={overlap:?} left={single_left:?}"
    );

    drop(renderer);
    dev.destroy_texture_view(view);
    dev.destroy_texture(tex);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

fn find_node_by_role_name(snap: &PresentationSnapshot, name: &str) -> NodeId {
    fn visit(node: &SnapshotNode, name: &str) -> Option<NodeId> {
        let SnapshotNode::Element(el) = node else {
            return None;
        };
        if el.semantics().label() == Some(name) {
            return Some(el.id());
        }
        for child in el.children() {
            if let Some(found) = visit(child, name) {
                return Some(found);
            }
        }
        None
    }
    for root in snap.roots() {
        if let Some(found) = visit(root, name) {
            return found;
        }
    }
    panic!("node `{name}` not found in snapshot");
}

#[test]
fn stage4b1_hdr_overlay_eligibility_and_visual_slice_invariant() {
    let vp = Viewport::new(400.0, 300.0, 1.0).expect("vp");

    // Case 1: 顶层无遮挡 HDR 叶节点 -> EligibleTopSlice + 切片严格不重叠覆盖全表。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 400px; height: 300px; position: relative; background: #101010">
                    <view label="bg" style="position: absolute; left: 10px; top: 10px; width: 100px; height: 100px; background: #204060" />
                    <view label="hdr-video" style="position: absolute; left: 140px; top: 20px; width: 180px; height: 120px; background: #000000" />
                </view>
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let hdr_id = find_node_by_role_name(&snap, "hdr-video");
        let scene = Scene::build(&snap, vp).expect("scene");

        let plan = scene.plan_visual_slices(
            &[
                HdrOverlayCandidate {
                    node_id: hdr_id,
                    surface_tag: 42,
                    is_hdr_content: true,
                },
                HdrOverlayCandidate {
                    node_id: find_node_by_role_name(&snap, "bg"),
                    surface_tag: 99,
                    is_hdr_content: false,
                },
            ],
            false,
        );
        assert!(matches!(
            plan.decisions[0].1,
            HdrOverlayDecision::EligibleTopSlice { .. }
        ));
        assert_eq!(
            plan.decisions[1].1,
            HdrOverlayDecision::FallbackToSharedFp16RenderGraph(HdrOverlayRejection::NonHdrContent)
        );
        assert_eq!(plan.omitted_main_items.len(), 1);
        assert!(plan.slices.iter().any(|s| matches!(
            s,
            VisualSlice::HdrOverlay {
                surface_tag: 42,
                ..
            }
        )));
    }

    // Case 2: 带 opacity / filter 祖先与旋转变换的 HDR 节点 -> 自动回退共享 FP16 Render-Graph。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 400px; height: 300px; position: relative; background: #101010">
                    <view style="opacity: 0.7; width: 120px; height: 100px">
                        <view label="hdr-in-opacity" style="width: 100px; height: 80px; background: #000000" />
                    </view>
                    <view label="hdr-rotated" style="position: absolute; left: 200px; top: 40px; width: 100px; height: 80px; transform: rotate(15deg); background: #000000" />
                </view>
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let scene = Scene::build(&snap, vp).expect("scene");
        let plan = scene.plan_visual_slices(
            &[
                HdrOverlayCandidate {
                    node_id: find_node_by_role_name(&snap, "hdr-in-opacity"),
                    surface_tag: 1,
                    is_hdr_content: true,
                },
                HdrOverlayCandidate {
                    node_id: find_node_by_role_name(&snap, "hdr-rotated"),
                    surface_tag: 2,
                    is_hdr_content: true,
                },
            ],
            true,
        );
        assert_eq!(
            plan.decisions[0].1,
            HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                HdrOverlayRejection::EffectAncestor
            )
        );
        assert_eq!(
            plan.decisions[1].1,
            HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                HdrOverlayRejection::UnsupportedTransform
            )
        );
        assert!(plan.omitted_main_items.is_empty());
    }

    // Case 3: 后续重叠主目标绘制（未开切片拆分 -> InterleavedWithoutSliceSplit；开启拆分 -> 3 切片保序）
    //         vs 后续跨边界 `backdrop-filter: blur(20px)` 采样域（即便盒体不重叠，只要 3*20px 核扫到视频即回退！）。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 400px; height: 300px; position: relative; background: #101010">
                    <view label="hdr-under-card" style="position: absolute; left: 10px; top: 10px; width: 120px; height: 100px; background: #000000" />
                    <view label="normal-card" style="position: absolute; left: 60px; top: 40px; width: 80px; height: 60px; background: #ffffff" />
                    <view label="hdr-near-glass" style="position: absolute; left: 200px; top: 10px; width: 100px; height: 100px; background: #000000" />
                    <view label="adjacent-glass" style="position: absolute; left: 310px; top: 10px; width: 80px; height: 100px; backdrop-filter: blur(20px); background: rgba(255, 255, 255, 0.2)" />
                </view>
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let scene = Scene::build(&snap, vp).expect("scene");
        let cands = [
            HdrOverlayCandidate {
                node_id: find_node_by_role_name(&snap, "hdr-under-card"),
                surface_tag: 10,
                is_hdr_content: true,
            },
            HdrOverlayCandidate {
                node_id: find_node_by_role_name(&snap, "hdr-near-glass"),
                surface_tag: 20,
                is_hdr_content: true,
            },
        ];

        let plan_no_split = scene.plan_visual_slices(&cands, false);
        assert_eq!(
            plan_no_split.decisions[0].1,
            HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                HdrOverlayRejection::InterleavedWithoutSliceSplit
            )
        );
        assert_eq!(
            plan_no_split.decisions[1].1,
            HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                HdrOverlayRejection::SubsequentBackdropOrBlendDomain
            )
        );

        let plan_split = scene.plan_visual_slices(&cands, true);
        assert!(matches!(
            plan_split.decisions[0].1,
            HdrOverlayDecision::EligibleInterleavedSliceSplit { .. }
        ));
        // 即使开启顶层切片拆分，后续跨边界 `backdrop-filter` 仍强制回退共享 FP16 Render-Graph！
        assert_eq!(
            plan_split.decisions[1].1,
            HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                HdrOverlayRejection::SubsequentBackdropOrBlendDomain
            )
        );
        assert!(
            plan_split.slices.len() >= 3,
            "interleaved slice split must yield bottom MainTarget -> HdrOverlay -> top MainTarget: {:?}",
            plan_split.slices
        );
    }
}

#[test]
fn stage4b1_optical_materials_continuous_kawase_scroll_stability_and_gutter_isolation() {
    // 1. 纯数学不变量检查：安全保护带与相位锁定格点。
    assert_eq!(optical_safe_gutter_px(3, 16), 24);
    assert_eq!(optical_safe_gutter_px(6, 20), 84);
    let plan_b = kawase_level_plan(6.0);
    assert_eq!((plan_b.level_lo, plan_b.level_hi), (2, 2));
    let pyr_a = build_phase_locked_pyramid(RectU32::new(32, 32, 128, 128), (0.0, 0.0), 4, 16);
    let pyr_b = build_phase_locked_pyramid(RectU32::new(32, 32, 128, 128), (0.0, 16.0), 4, 16);
    // 滚动整数 `16 = 1 * 2^4` 时，level 4 的相位余量严格保持不变（零亚纹素漂移）。
    assert!(
        (pyr_a[4].phase_in_level0.1 - pyr_b[4].phase_in_level0.1).abs() < 1e-4,
        "2^k phase lock broken: a={:?} b={:?}",
        pyr_a[4],
        pyr_b[4]
    );

    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();

    // 2. 240Hz 1px 细笔画滚动零闪烁回归：1px 黑白交替横纹以小步长滚动，Dual Kawase 内部亮度方差极低。
    {
        let w = 128u32;
        let h = 128u32;
        let bg_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage4b1 scroll stripes bg"),
                w,
                h,
                TextureFormat::Bgra8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
            .expect("bg tex");
        let bg_view = dev
            .create_texture_view(bg_tex, &TextureViewDescriptor::default())
            .expect("bg view");
        let dst_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage4b1 scroll stripes dst"),
                w,
                h,
                TextureFormat::Bgra8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst tex");
        let dst_view = dev
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("dst view");

        let mut renderer = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, w as u16, h as u16).expect("cfg"),
        );
        let mut means = Vec::new();
        for scroll_y in [0i32, 1, 2, 3, 5, 8, 13] {
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                // 模拟 1px 细笔画文字行（内容空间 `cy = y + scroll_y` 周期 2px 黑白交替）。
                let cy = (y as i32) + scroll_y;
                let v = if cy.rem_euclid(2) == 0 { 255u8 } else { 0u8 };
                for x in 0..w {
                    let off = ((y * w + x) * 4) as usize;
                    pixels[off..off + 4].copy_from_slice(&[v, v, v, 255]);
                }
            }
            upload_tex(&dev, bg_tex, &pixels, w * 4, w, h);
            let mut rec = dev.create_command_recorder(Some("scroll kawase"));
            rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
            renderer.encode_optical_material(
                &mut rec,
                bg_view,
                (w, h),
                RectU32::new(0, 0, w, h),
                dst_view,
                (w, h),
                RectU32::new(16, 16, 96, 96),
                OpticalMaterialSpec::DualKawase {
                    blur_radius: 12.0,
                    content_origin: (0.0, scroll_y as f32),
                    karis_hdr: false,
                    corner_radius: 8.0,
                },
            );
            dev.submit(dev.finish_recorder(rec)).expect("submit scroll");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(w, h), TextureFormat::Bgra8Unorm)
                .expect("rb scroll");
            let bpr = rb.bytes_per_row as usize;
            let mut sum = 0.0_f64;
            let mut count = 0usize;
            for y in 40..88 {
                for x in 40..88 {
                    let off = (y as usize) * bpr + (x as usize) * 4;
                    sum += f64::from(rb.bytes[off]) / 255.0;
                    count += 1;
                }
            }
            means.push(sum / (count as f64));
        }
        let min_m = means.iter().copied().fold(f64::INFINITY, f64::min);
        let max_m = means.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(
            max_m - min_m < 0.015 && (min_m - 0.5).abs() < 0.05,
            "1px scrolling stripes behind phase-locked 13-tap Dual Kawase must stay flicker-free (~0.5): means={means:?}"
        );

        drop(renderer);
        dev.destroy_texture_view(dst_view);
        dev.destroy_texture(dst_tex);
        dev.destroy_texture_view(bg_view);
        dev.destroy_texture(bg_tex);
    }

    // 3. Dual Kawase C⁰ 连续性跨边界无跳变（`r = 1.99 vs 2.01`, `5.99 vs 6.01`, `13.99 vs 14.01`）
    //    + Progressive Blur 单 Pass 方向性渐变模糊。
    {
        let w = 128u32;
        let h = 128u32;
        let mut step_px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                let v = if x < 64 { 240u8 } else { 16u8 };
                step_px[off..off + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let bg_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage4b1 cont bg"),
                w,
                h,
                TextureFormat::Bgra8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
            .expect("bg");
        upload_tex(&dev, bg_tex, &step_px, w * 4, w, h);
        let bg_view = dev
            .create_texture_view(bg_tex, &TextureViewDescriptor::default())
            .expect("bg view");
        let dst_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage4b1 cont dst"),
                w,
                h,
                TextureFormat::Bgra8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst");
        let dst_view = dev
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("dst view");

        let mut renderer = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, w as u16, h as u16).expect("cfg"),
        );

        let mut eval_kawase = |radius: f32| -> Vec<u8> {
            let mut rec = dev.create_command_recorder(Some("cont kawase"));
            rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
            renderer.encode_optical_material(
                &mut rec,
                bg_view,
                (w, h),
                RectU32::new(0, 0, w, h),
                dst_view,
                (w, h),
                RectU32::new(0, 0, w, h),
                OpticalMaterialSpec::DualKawase {
                    blur_radius: radius,
                    content_origin: (0.0, 0.0),
                    karis_hdr: false,
                    corner_radius: 0.0,
                },
            );
            dev.submit(dev.finish_recorder(rec)).expect("submit cont");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(w, h), TextureFormat::Bgra8Unorm)
                .expect("rb cont");
            let bpr = rb.bytes_per_row as usize;
            let mut row = Vec::with_capacity(w as usize);
            for x in 0..w {
                row.push(rb.bytes[64 * bpr + (x as usize) * 4]);
            }
            row
        };

        for (r_a, r_b) in [(1.99_f32, 2.01), (5.99, 6.01), (13.99, 14.01)] {
            let row_a = eval_kawase(r_a);
            let row_b = eval_kawase(r_b);
            let max_jump = row_a
                .iter()
                .zip(row_b.iter())
                .map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs())
                .max()
                .unwrap_or(0);
            assert!(
                max_jump <= 3,
                "Dual Kawase must be C0 continuous across integer boundary {r_a}->{r_b}, max_jump={max_jump}"
            );
        }

        // Progressive Blur: 纵向高频黑白条纹，左端清晰(0px) -> 右端重度模糊(16px)。
        let mut vstripes = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            let v = if (y / 2) % 2 == 0 { 255u8 } else { 0u8 };
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                vstripes[off..off + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        upload_tex(&dev, bg_tex, &vstripes, w * 4, w, h);
        let mut rec = dev.create_command_recorder(Some("progressive blur"));
        rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
        renderer.encode_optical_material(
            &mut rec,
            bg_view,
            (w, h),
            RectU32::new(0, 0, w, h),
            dst_view,
            (w, h),
            RectU32::new(0, 0, w, h),
            OpticalMaterialSpec::ProgressiveBlur {
                min_radius: 0.0,
                max_radius: 16.0,
                start: (8.0, 64.0),
                end: (120.0, 64.0),
                smooth: true,
                content_origin: (0.0, 0.0),
                corner_radius: 0.0,
            },
        );
        dev.submit(dev.finish_recorder(rec)).expect("submit prog");
        renderer.clear_post_ephemeral_bgs();
        let rb = ctx
            .readback_texture(dst_tex, Extent3d::d2(w, h), TextureFormat::Bgra8Unorm)
            .expect("rb prog");
        let bpr = rb.bytes_per_row as usize;
        let col_contrast = |col: u32| -> i32 {
            let mut mn = 255i32;
            let mut mx = 0i32;
            // 取远离上下 `EdgeMode::Clamp` 边界（±32px 模糊半径）的中心带测量周期条纹平滑度。
            for y in 44..84 {
                let v = i32::from(rb.bytes[(y as usize) * bpr + (col as usize) * 4]);
                mn = mn.min(v);
                mx = mx.max(v);
            }
            mx - mn
        };
        let left_c = col_contrast(8);
        let mid_c = col_contrast(64);
        let right_c = col_contrast(120);
        assert!(
            left_c > 200 && mid_c < left_c - 40 && right_c < 15,
            "ProgressiveBlur must transition smoothly sharp->blur: left={left_c} mid={mid_c} right={right_c}"
        );

        drop(renderer);
        dev.destroy_texture_view(dst_view);
        dev.destroy_texture(dst_tex);
        dev.destroy_texture_view(bg_view);
        dev.destroy_texture(bg_tex);
    }

    // 4. Liquid Glass 安全保护带隔离（四周纯红相邻图集槽位零渗色）+ Fresnel 边缘高光 + Acrylic & Mica（FP16 轨）。
    {
        let aw = 192u32;
        let ah = 192u32;
        let slot = RectU32::new(32, 32, 128, 128);
        let mut atlas_bytes = vec![0u8; (aw * ah * 8) as usize];
        let red_fp16 = pack_rgba16f([1.0, 0.0, 0.0, 1.0]);
        let blue_fp16 = pack_rgba16f([0.0, 0.25, 0.9, 1.0]);
        for y in 0..ah {
            for x in 0..aw {
                let inside = x >= slot.x
                    && x < slot.x + slot.width
                    && y >= slot.y
                    && y < slot.y + slot.height;
                let off = ((y * aw + x) * 8) as usize;
                atlas_bytes[off..off + 8].copy_from_slice(if inside {
                    &blue_fp16
                } else {
                    &red_fp16
                });
            }
        }
        let atlas_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage4b1 liquid glass atlas"),
                aw,
                ah,
                TextureFormat::Rgba16Float,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
            .expect("atlas tex");
        upload_tex(&dev, atlas_tex, &atlas_bytes, aw * 8, aw, ah);
        let atlas_view = dev
            .create_texture_view(atlas_tex, &TextureViewDescriptor::default())
            .expect("atlas view");

        let dst_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage4b1 liquid glass dst"),
                aw,
                ah,
                TextureFormat::Rgba16Float,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst tex");
        let dst_view = dev
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("dst view");

        let mut renderer = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Rgba16Float, aw as u16, ah as u16).expect("cfg"),
        );

        // 4a. Liquid Glass（无高光无红调）：即使 refract_px=16 + dispersion=0.2，槽位四周的纯红邻槽绝不允许渗入 1 个像素！
        {
            let mut rec = dev.create_command_recorder(Some("liquid glass isolation"));
            rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
            renderer.encode_optical_material(
                &mut rec,
                atlas_view,
                (aw, ah),
                slot,
                dst_view,
                (aw, ah),
                slot,
                OpticalMaterialSpec::LiquidGlass {
                    blur_radius: 10.0,
                    bezel_width: 24.0,
                    refract_px: 16.0,
                    dispersion: 0.2,
                    specular: 0.0,
                    tint_rgba: [0.0, 0.2, 0.8, 0.1],
                    corner_radius: 20.0,
                    content_origin: (0.0, 0.0),
                },
            );
            dev.submit(dev.finish_recorder(rec)).expect("submit lg iso");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(aw, ah), TextureFormat::Rgba16Float)
                .expect("rb lg iso");
            let bpr = rb.bytes_per_row as usize;
            let mut max_red = 0.0_f32;
            for y in slot.y..(slot.y + slot.height) {
                for x in slot.x..(slot.x + slot.width) {
                    let off = (y as usize) * bpr + (x as usize) * 8;
                    let px = unpack_rgba16f(&rb.bytes[off..off + 8]);
                    max_red = max_red.max(px[0]);
                }
            }
            assert!(
                max_red <= 1e-3,
                "Liquid Glass refracted sample leaked red from neighboring atlas slot! max_red={max_red}"
            );
        }

        // 4b. Liquid Glass 开启 Fresnel 边缘高光：曲面边缘严格亮于内部平坦区。
        {
            let mut rec = dev.create_command_recorder(Some("liquid glass fresnel"));
            rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
            renderer.encode_optical_material(
                &mut rec,
                atlas_view,
                (aw, ah),
                slot,
                dst_view,
                (aw, ah),
                slot,
                OpticalMaterialSpec::LiquidGlass {
                    blur_radius: 8.0,
                    bezel_width: 24.0,
                    refract_px: 12.0,
                    dispersion: 0.1,
                    specular: 0.8,
                    tint_rgba: [0.0, 0.2, 0.8, 0.1],
                    corner_radius: 20.0,
                    content_origin: (0.0, 0.0),
                },
            );
            dev.submit(dev.finish_recorder(rec))
                .expect("submit lg spec");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(aw, ah), TextureFormat::Rgba16Float)
                .expect("rb lg spec");
            let bpr = rb.bytes_per_row as usize;
            let center = unpack_rgba16f(&rb.bytes[96 * bpr + 96 * 8..96 * bpr + 96 * 8 + 8]);
            let rim = unpack_rgba16f(&rb.bytes[34 * bpr + 96 * 8..34 * bpr + 96 * 8 + 8]);
            assert!(
                rim[0] > center[0] + 0.15,
                "Liquid Glass Fresnel rim must brighten edge relative to interior: rim={rim:?} center={center:?}"
            );
        }

        // 4c. Acrylic 与 Mica 在 FP16 轨上均正确完成光度调和 + 色调混合，零 NaN 与零渗色。
        for spec in [
            OpticalMaterialSpec::Acrylic {
                blur_radius: 18.0,
                tint_rgba: [0.9, 0.9, 0.95, 0.45],
                luminosity_opacity: 0.65,
                noise_strength: 0.02,
                corner_radius: 12.0,
                content_origin: (0.0, 0.0),
            },
            OpticalMaterialSpec::Mica {
                blur_radius: 56.0,
                tint_rgba: [0.15, 0.18, 0.22, 0.55],
                luminosity_opacity: 0.8,
                corner_radius: 12.0,
                content_origin: (0.0, 0.0),
            },
        ] {
            let mut rec = dev.create_command_recorder(Some("acrylic/mica fp16"));
            rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
            renderer.encode_optical_material(
                &mut rec,
                atlas_view,
                (aw, ah),
                slot,
                dst_view,
                (aw, ah),
                slot,
                spec,
            );
            dev.submit(dev.finish_recorder(rec))
                .expect("submit acrylic/mica");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(aw, ah), TextureFormat::Rgba16Float)
                .expect("rb acrylic/mica");
            let bpr = rb.bytes_per_row as usize;
            let center = unpack_rgba16f(&rb.bytes[96 * bpr + 96 * 8..96 * bpr + 96 * 8 + 8]);
            assert!(
                center.iter().all(|c| c.is_finite() && *c >= 0.0) && center[3] > 0.98,
                "Acrylic/Mica FP16 center must be finite opaque blended color: {center:?}"
            );
        }

        drop(renderer);
        dev.destroy_texture_view(dst_view);
        dev.destroy_texture(dst_tex);
        dev.destroy_texture_view(atlas_view);
        dev.destroy_texture(atlas_tex);
    }

    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}
