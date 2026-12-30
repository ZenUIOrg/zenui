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
    GpuRenderer, HdrOverlayCandidate, HdrOverlayDecision, HdrOverlayRejection, OutputPassParams,
    RenderTargetConfig, Scene, Viewport, VisualSlice,
};

use super::context;

pub(super) fn upload_tex<D: RenderDevice>(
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

pub(super) fn pack_rgba16f(rgba: [f32; 4]) -> [u8; 8] {
    let mut out = [0u8; 8];
    for (i, c) in rgba.into_iter().enumerate() {
        out[i * 2..i * 2 + 2].copy_from_slice(&f32_to_f16(c).to_le_bytes());
    }
    out
}

pub(super) fn unpack_rgba16f(bytes: &[u8]) -> [f32; 4] {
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

    // 3b. 单 `CommandRecorder` 连续录制两次不同参数的 `encode_output_pass`（零偏移 0 覆写）+ NaN/Inf 参数净化。
    {
        let mut rec = dev.create_command_recorder(Some("multi output pass single recorder"));
        rec.clear_resource(dst_fp16_view, ClearColor::TRANSPARENT);
        renderer.encode_output_pass(
            &mut rec,
            src_view,
            dst_fp16_view,
            TextureFormat::Rgba16Float,
            w,
            h,
            OutputPassParams {
                mode: OutputColorTransformMode::Identity,
                sdr_white_level_nits: f32::NAN,
                max_nits_or_edr_headroom: f32::INFINITY,
            },
            &[RectU32::new(0, 0, 16, 16)],
            false,
        );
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
            &[RectU32::new(0, 16, 16, 16)],
            false,
        );
        dev.submit(dev.finish_recorder(rec))
            .expect("submit multi output pass");
        renderer.clear_post_ephemeral_bgs();
        let rb = ctx
            .readback_texture(dst_fp16, Extent3d::d2(w, h), TextureFormat::Rgba16Float)
            .expect("rb multi output pass");
        let bpr = rb.bytes_per_row as usize;
        let top_px = unpack_rgba16f(&rb.bytes[4 * bpr + 4 * 8..4 * bpr + 4 * 8 + 8]);
        let bot_px = unpack_rgba16f(&rb.bytes[20 * bpr + 4 * 8..20 * bpr + 4 * 8 + 8]);
        assert!(
            top_px.iter().all(|c| c.is_finite()) && (top_px[0] - patch_sdr_alpha[0]).abs() < 0.01,
            "first OutputPass call clobbered by second call or NaN: top={top_px:?}"
        );
        assert!(
            bot_px.iter().all(|c| c.is_finite())
                && (bot_px[0] - patch_hdr_peak[0] * 3.0).abs() < 0.05
                && (bot_px[3] - patch_hdr_peak[3]).abs() < 0.01,
            "second OutputPass call WindowsHdrScRgb failed: bot={bot_px:?}"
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
        let mut cursor = 0usize;
        for slice in &plan_split.slices {
            match slice {
                VisualSlice::MainTarget { item_range } => {
                    assert_eq!(item_range.start, cursor);
                    assert!(item_range.end > item_range.start);
                    cursor = item_range.end;
                }
                VisualSlice::HdrOverlay { item_index, .. } => {
                    assert_eq!(*item_index as usize, cursor);
                    cursor += 1;
                }
            }
        }
        assert!(cursor > 0);
    }

    // Case 4: 拆分为 `BackdropOnly` + `ForegroundOnly` 的层叠上下文根不得误判为可独占 HDR 子视觉；
    //         重复传入同一候选节点时 `decisions` 仅首个获批，严格保持与 `slices`/`omitted_main_items` 1:1 一致。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 400px; height: 300px; position: relative; background: #101010">
                    <view label="split-sc" style="position: absolute; left: 10px; top: 10px; width: 120px; height: 80px; z-index: 1; background: #203040; outline: 2px solid #ffffff">
                        <view style="width: 40px; height: 40px; background: #808080" />
                    </view>
                    <view label="dup-hdr" style="position: absolute; left: 200px; top: 20px; width: 100px; height: 80px; background: #000000" />
                </view>
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let scene = Scene::build(&snap, vp).expect("scene");
        let split_id = find_node_by_role_name(&snap, "split-sc");
        let dup_id = find_node_by_role_name(&snap, "dup-hdr");
        let plan = scene.plan_visual_slices(
            &[
                HdrOverlayCandidate {
                    node_id: split_id,
                    surface_tag: 7,
                    is_hdr_content: true,
                },
                HdrOverlayCandidate {
                    node_id: dup_id,
                    surface_tag: 8,
                    is_hdr_content: true,
                },
                HdrOverlayCandidate {
                    node_id: dup_id,
                    surface_tag: 9,
                    is_hdr_content: true,
                },
            ],
            true,
        );
        assert_eq!(
            plan.decisions[0].1,
            HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                HdrOverlayRejection::InterleavedWithoutSliceSplit
            ),
            "split BackdropOnly/ForegroundOnly stacking context must not be accepted as single HdrOverlay"
        );
        assert!(matches!(
            plan.decisions[1].1,
            HdrOverlayDecision::EligibleTopSlice { .. }
        ));
        assert_eq!(
            plan.decisions[2].1,
            HdrOverlayDecision::FallbackToSharedFp16RenderGraph(
                HdrOverlayRejection::InterleavedWithoutSliceSplit
            ),
            "duplicate HDR candidate for same node must fall back to preserve 1:1 decisions/slices parity"
        );
        assert_eq!(plan.omitted_main_items.len(), 1);
        let overlay_count = plan
            .slices
            .iter()
            .filter(|s| matches!(s, VisualSlice::HdrOverlay { .. }))
            .count();
        assert_eq!(overlay_count, 1);
    }
}
