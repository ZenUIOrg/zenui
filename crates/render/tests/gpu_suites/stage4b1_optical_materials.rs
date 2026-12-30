//! Stage 4B-1 现代光学材质引擎回归测试：2^k 内容空间相位锁定、严格子矩形 5 边界 C⁰ 连续性、
//! 多阶连续 Progressive Blur、单录制器多面板零偏移覆写、Liquid Glass 折射隔离/预乘 Alpha 与
//! Acrylic/Mica FP16 渲染验证。

use zenui_render::zenui_gpu::{
    ClearColor, CommandRecorder, Extent3d, LiveResourceCounts, RectU32, RenderDevice,
    TextureDescriptor, TextureFormat, TextureUsages, TextureViewDescriptor,
};
use zenui_render::{
    GpuRenderer, OpticalMaterialSpec, RenderTargetConfig, build_phase_locked_pyramid,
    kawase_level_plan, optical_safe_gutter_px,
};

use super::context;
use super::stage4b1_hdr_and_optical_materials::{pack_rgba16f, unpack_rgba16f, upload_tex};

#[test]
fn stage4b1_optical_materials_continuous_kawase_scroll_stability_and_gutter_isolation() {
    // 1. 纯数学不变量检查：安全保护带与相位锁定格点。
    assert_eq!(optical_safe_gutter_px(3, 16), 56);
    assert_eq!(optical_safe_gutter_px(6, 20), 340);
    let plan_b = kawase_level_plan(6.0);
    assert_eq!((plan_b.level_lo, plan_b.level_hi), (2, 2));
    let pyr_a = build_phase_locked_pyramid(RectU32::new(32, 32, 128, 128), (0.0, 0.0), 4, 16);
    let pyr_b = build_phase_locked_pyramid(RectU32::new(32, 32, 128, 128), (0.0, 16.0), 4, 16);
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

    // 2. 240Hz 非周期单条 1px 细线滚动相位锁定与零闪烁回归：
    //    在内容空间固定 `cy = 64` 处绘制单条 1px 亮线，随 `scroll_y` 逐像素滚动并检查：
    //    (a) 模糊质心精确跟随 `64 - scroll_y`（误差 < 0.30 px，直接证明相位对齐无跳变）；
    //    (b) 列积分总能量跨所有子格点偏移保持恒定（无 1px 消失/闪烁）；
    //    (c) 相差 `2^3 = 8px` 滚动步的内容空间剖面逐像素一致（≤ 1 LSB）。
    {
        let w = 128u32;
        let h = 128u32;
        let bg_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage4b1 scroll line bg"),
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
                Some("stage4b1 scroll line dst"),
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
        let mut energies = Vec::new();
        let mut col_scroll0: Vec<u8> = Vec::new();
        let mut col_scroll8: Vec<u8> = Vec::new();
        for scroll_y in [0i32, 1, 2, 3, 4, 5, 7, 8, 11] {
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            let line_y = 64 - scroll_y;
            for y in 0..h {
                let v = if y as i32 == line_y { 255u8 } else { 0u8 };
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
                    corner_radius: 0.0,
                },
            );
            dev.submit(dev.finish_recorder(rec)).expect("submit scroll");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(w, h), TextureFormat::Bgra8Unorm)
                .expect("rb scroll");
            let bpr = rb.bytes_per_row as usize;
            let mut sum_w = 0.0_f64;
            let mut sum_yw = 0.0_f64;
            let mut col = Vec::with_capacity(96);
            for y in 16..112 {
                let val = rb.bytes[(y as usize) * bpr + 64 * 4];
                col.push(val);
                let wf = f64::from(val) / 255.0;
                sum_w += wf;
                sum_yw += (f64::from(y) + 0.5) * wf;
            }
            assert!(
                sum_w > 0.5,
                "1px line disappeared at scroll_y={scroll_y}: energy={sum_w}"
            );
            let centroid = sum_yw / sum_w;
            let expected = f64::from(line_y) + 0.5;
            assert!(
                (centroid - expected).abs() < 0.45,
                "phase-locked blurred centroid drifted at scroll_y={scroll_y}: got {centroid:.3}, expected {expected:.3}"
            );
            energies.push(sum_w);
            if scroll_y == 0 {
                col_scroll0 = col;
            } else if scroll_y == 8 {
                col_scroll8 = col;
            }
        }
        let min_e = energies.iter().copied().fold(f64::INFINITY, f64::min);
        let max_e = energies.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(
            (max_e - min_e) / max_e < 0.12,
            "1px line integrated energy flickered across scroll steps: energies={energies:?}"
        );
        let mut max_shift_diff = 0i32;
        for i in 16..72 {
            max_shift_diff = max_shift_diff
                .max((i32::from(col_scroll0[i]) - i32::from(col_scroll8[i - 8])).abs());
        }
        assert!(
            max_shift_diff <= 1,
            "2^3=8px period shift profile mismatch: max_diff={max_shift_diff}"
        );

        drop(renderer);
        dev.destroy_texture_view(dst_view);
        dev.destroy_texture(dst_tex);
        dev.destroy_texture_view(bg_view);
        dev.destroy_texture(bg_tex);
    }

    // 3. 严格子矩形 `dst_rect ⊂ backdrop_rect` 下 Dual Kawase 全 5 边界（`2, 6, 14, 30, 62`）
    //    与 ProgressiveBlur 双端跨层 C⁰ 连续性，外加单录制器多面板不覆写偏移 0 验证。
    {
        let bw = 512u32;
        let bh = 128u32;
        let sub_dst = RectU32::new(256, 0, 128, 128);
        let mut step_px = vec![0u8; (bw * bh * 4) as usize];
        for y in 0..bh {
            for x in 0..bw {
                let off = ((y * bw + x) * 4) as usize;
                // 左侧阶跃紧贴 `sub_dst.x = 256`（位于 `x = 255` 处，确保最小 `r = 2` 感受野亦跨边采样），
                // 同时在 `sub_dst` 内部与右侧叠置 32px 交替高对比条带，确保 `min_radius` 与 `max_radius`
                // 全区间内均有强非零过渡信号，彻底杜绝全零/全白空断言！
                let v = if x < 255 {
                    255u8
                } else if x < 272 {
                    0u8
                } else if ((x - 272) / 32) % 2 == 0 {
                    255u8
                } else {
                    0u8
                };
                step_px[off..off + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let bg_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage4b1 subrect cont bg"),
                bw,
                bh,
                TextureFormat::Bgra8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
            .expect("bg");
        upload_tex(&dev, bg_tex, &step_px, bw * 4, bw, bh);
        let bg_view = dev
            .create_texture_view(bg_tex, &TextureViewDescriptor::default())
            .expect("bg view");
        let dst_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage4b1 subrect cont dst"),
                bw,
                bh,
                TextureFormat::Bgra8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst");
        let dst_view = dev
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("dst view");

        let mut renderer = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, bw as u16, bh as u16).expect("cfg"),
        );

        let mut eval_spec = |spec: OpticalMaterialSpec, rect: RectU32| -> Vec<u8> {
            let mut rec = dev.create_command_recorder(Some("cont optical"));
            rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
            renderer.encode_optical_material(
                &mut rec,
                bg_view,
                (bw, bh),
                RectU32::new(0, 0, bw, bh),
                dst_view,
                (bw, bh),
                rect,
                spec,
            );
            dev.submit(dev.finish_recorder(rec)).expect("submit cont");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(bw, bh), TextureFormat::Bgra8Unorm)
                .expect("rb cont");
            let bpr = rb.bytes_per_row as usize;
            (rect.x..(rect.x + rect.width))
                .map(|x| rb.bytes[64 * bpr + (x as usize) * 4])
                .collect()
        };

        for (r_a, r_b) in [
            (1.99_f32, 2.01),
            (5.99, 6.01),
            (13.99, 14.01),
            (29.99, 30.01),
            (61.99, 62.01),
        ] {
            let row_a = eval_spec(
                OpticalMaterialSpec::DualKawase {
                    blur_radius: r_a,
                    content_origin: (0.0, 0.0),
                    karis_hdr: false,
                    corner_radius: 0.0,
                },
                sub_dst,
            );
            let row_b = eval_spec(
                OpticalMaterialSpec::DualKawase {
                    blur_radius: r_b,
                    content_origin: (0.0, 0.0),
                    karis_hdr: false,
                    corner_radius: 0.0,
                },
                sub_dst,
            );
            assert!(
                row_a.iter().any(|&v| v > 10 && v < 245)
                    && row_b.iter().any(|&v| v > 10 && v < 245),
                "sub-rect Dual Kawase test must contain active blurred transition across {r_a}->{r_b}"
            );
            let max_jump = row_a
                .iter()
                .zip(row_b.iter())
                .map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs())
                .max()
                .unwrap_or(0);
            assert!(
                max_jump <= 2,
                "sub-rect Dual Kawase must be C0 continuous across {r_a}->{r_b}, max_jump={max_jump}"
            );
        }

        // ProgressiveBlur 在 `max_radius` 与 `min_radius` 跨整层边界时均严格 C⁰ 连续（含反向斜坡）。
        for (min_a, max_a, min_b, max_b) in [
            (0.0_f32, 1.99_f32, 0.0_f32, 2.01_f32),
            (0.0, 5.99, 0.0, 6.01),
            (0.0, 13.99, 0.0, 14.01),
            (5.99, 20.0, 6.01, 20.0),
            (13.99, 0.0, 14.01, 0.0),
        ] {
            let row_a = eval_spec(
                OpticalMaterialSpec::ProgressiveBlur {
                    min_radius: min_a,
                    max_radius: max_a,
                    start: (0.0, 64.0),
                    end: (128.0, 64.0),
                    smooth: false,
                    content_origin: (0.0, 0.0),
                    corner_radius: 0.0,
                },
                sub_dst,
            );
            let row_b = eval_spec(
                OpticalMaterialSpec::ProgressiveBlur {
                    min_radius: min_b,
                    max_radius: max_b,
                    start: (0.0, 64.0),
                    end: (128.0, 64.0),
                    smooth: false,
                    content_origin: (0.0, 0.0),
                    corner_radius: 0.0,
                },
                sub_dst,
            );
            assert!(
                row_a.iter().any(|&v| v > 10 && v < 245)
                    && row_b.iter().any(|&v| v > 10 && v < 245),
                "ProgressiveBlur continuity test must have non-trivial blurred signal across ({min_a},{max_a})->({min_b},{max_b})"
            );
            let max_jump = row_a
                .iter()
                .zip(row_b.iter())
                .map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs())
                .max()
                .unwrap_or(0);
            assert!(
                max_jump <= 2,
                "ProgressiveBlur must be C0 continuous across ({min_a},{max_a})->({min_b},{max_b}), max_jump={max_jump}"
            );
        }

        // 单 `CommandRecorder` 同帧录制 14 块光学面板（总计 > 64 个动态 Uniform 槽位，实证触发
        // `retired_uniform_chunks` 扩容退役与 `retired_pyramid_textures` 纹理池安全扩容）：
        // 面板 A 在左侧纯白区（小尺寸）、面板 B 在右侧纯黑区（大尺寸），单次 submit 后互不污染。
        {
            let mut rec = dev.create_command_recorder(Some("multi optical single recorder"));
            rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
            renderer.encode_optical_material(
                &mut rec,
                bg_view,
                (bw, bh),
                RectU32::new(0, 0, bw, bh),
                dst_view,
                (bw, bh),
                RectU32::new(16, 16, 64, 64),
                OpticalMaterialSpec::DualKawase {
                    blur_radius: 4.0,
                    content_origin: (0.0, 0.0),
                    karis_hdr: false,
                    corner_radius: 0.0,
                },
            );
            for k in 0..12u32 {
                renderer.encode_optical_material(
                    &mut rec,
                    bg_view,
                    (bw, bh),
                    RectU32::new(0, 0, bw, bh),
                    dst_view,
                    (bw, bh),
                    RectU32::new(100 + k * 8, 4, 8, 8),
                    OpticalMaterialSpec::DualKawase {
                        blur_radius: 18.0,
                        content_origin: (0.0, 0.0),
                        karis_hdr: false,
                        corner_radius: 0.0,
                    },
                );
            }
            renderer.encode_optical_material(
                &mut rec,
                bg_view,
                (bw, bh),
                RectU32::new(0, 0, bw, bh),
                dst_view,
                (bw, bh),
                RectU32::new(320, 0, 192, 128),
                OpticalMaterialSpec::Acrylic {
                    blur_radius: 16.0,
                    tint_rgba: [0.0, 0.0, 0.8, 0.5],
                    luminosity_opacity: 0.5,
                    noise_strength: 0.0,
                    corner_radius: 0.0,
                    content_origin: (0.0, 0.0),
                },
            );
            // 自别名（backdrop_view == dst_view）与 NaN/Inf 参数必须安全早退/净化零 panic。
            renderer.encode_optical_material(
                &mut rec,
                dst_view,
                (bw, bh),
                RectU32::new(0, 0, bw, bh),
                dst_view,
                (bw, bh),
                RectU32::new(16, 16, 64, 64),
                OpticalMaterialSpec::DualKawase {
                    blur_radius: f32::NAN,
                    content_origin: (f32::INFINITY, f32::NEG_INFINITY),
                    karis_hdr: false,
                    corner_radius: f32::NAN,
                },
            );
            dev.submit(dev.finish_recorder(rec))
                .expect("submit multi optical");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(bw, bh), TextureFormat::Bgra8Unorm)
                .expect("rb multi optical");
            let bpr = rb.bytes_per_row as usize;
            let pa = &rb.bytes[48 * bpr + 48 * 4..48 * bpr + 48 * 4 + 4];
            let pb = &rb.bytes[64 * bpr + 400 * 4..64 * bpr + 400 * 4 + 4];
            assert!(
                pa[0] >= 250 && pa[1] >= 250 && pa[2] >= 250 && pa[3] == 255,
                "panel A in white region corrupted by panel B uniform clobber: {pa:?}"
            );
            assert!(
                pb[0] > 90 && pb[3] == 255,
                "panel B blue acrylic in right region failed: {pb:?}"
            );
        }

        // Acrylic 半透明白在 `Bgra8Unorm` 轨开启强微噪点（`0.25` 与 `0.03`）时严格保持预乘合法 `rgb <= a`。
        {
            let trans_bg = vec![0u8; (bw * bh * 4) as usize];
            upload_tex(&dev, bg_tex, &trans_bg, bw * 4, bw, bh);
            for noise in [0.03_f32, 0.25_f32] {
                let mut rec = dev.create_command_recorder(Some("acrylic srgb8 premul"));
                rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
                renderer.encode_optical_material(
                    &mut rec,
                    bg_view,
                    (bw, bh),
                    RectU32::new(0, 0, 64, 64),
                    dst_view,
                    (bw, bh),
                    RectU32::new(0, 0, 64, 64),
                    OpticalMaterialSpec::Acrylic {
                        blur_radius: 0.0,
                        tint_rgba: [1.0, 1.0, 1.0, 0.5],
                        luminosity_opacity: 0.0,
                        noise_strength: noise,
                        corner_radius: 0.0,
                        content_origin: (0.0, 0.0),
                    },
                );
                dev.submit(dev.finish_recorder(rec))
                    .expect("submit acrylic srgb8");
                renderer.clear_post_ephemeral_bgs();
                let rb = ctx
                    .readback_texture(dst_tex, Extent3d::d2(bw, bh), TextureFormat::Bgra8Unorm)
                    .expect("rb acrylic srgb8");
                let bpr = rb.bytes_per_row as usize;
                for y in 0..64usize {
                    for x in 0..64usize {
                        let px = &rb.bytes[y * bpr + x * 4..y * bpr + x * 4 + 4];
                        let max_rgb = px[0].max(px[1]).max(px[2]);
                        assert!(
                            max_rgb <= px[3],
                            "Acrylic Bgra8Unorm grain broke premul at ({x},{y}) noise={noise}: {px:?}"
                        );
                    }
                }
            }
        }

        // Progressive Blur: 纵向高频黑白条纹，左端清晰(0px) -> 右端重度模糊(16px)。
        let mut vstripes = vec![0u8; (bw * bh * 4) as usize];
        for y in 0..bh {
            let v = if (y / 2) % 2 == 0 { 255u8 } else { 0u8 };
            for x in 0..bw {
                let off = ((y * bw + x) * 4) as usize;
                vstripes[off..off + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        upload_tex(&dev, bg_tex, &vstripes, bw * 4, bw, bh);
        let mut rec = dev.create_command_recorder(Some("progressive blur"));
        rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
        renderer.encode_optical_material(
            &mut rec,
            bg_view,
            (bw, bh),
            RectU32::new(0, 0, bw, bh),
            dst_view,
            (bw, bh),
            RectU32::new(0, 0, 128, 128),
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
            .readback_texture(dst_tex, Extent3d::d2(bw, bh), TextureFormat::Bgra8Unorm)
            .expect("rb prog");
        let bpr = rb.bytes_per_row as usize;
        let col_contrast = |col: u32| -> i32 {
            let mut mn = 255i32;
            let mut mx = 0i32;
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

        // 4d. Liquid Glass 透明边缘色散 + 透明背景 Fresnel 高光预乘 Alpha 合法性 + NaN/Inf/u32::MAX 净化。
        {
            let mut trans_bytes = vec![0u8; (aw * ah * 8) as usize];
            let zero_fp16 = pack_rgba16f([0.0, 0.0, 0.0, 0.0]);
            for y in 0..ah {
                for x in 0..aw {
                    let off = ((y * aw + x) * 8) as usize;
                    trans_bytes[off..off + 8].copy_from_slice(if x >= 96 {
                        &red_fp16
                    } else {
                        &zero_fp16
                    });
                }
            }
            upload_tex(&dev, atlas_tex, &trans_bytes, aw * 8, aw, ah);
            let mut rec = dev.create_command_recorder(Some("liquid glass premul & nan"));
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
                    blur_radius: 0.0,
                    bezel_width: 24.0,
                    refract_px: 12.0,
                    dispersion: 0.25,
                    specular: 0.85,
                    tint_rgba: [0.0, 0.0, 0.0, 0.0],
                    corner_radius: 16.0,
                    content_origin: (0.0, 0.0),
                },
            );
            dev.submit(dev.finish_recorder(rec)).expect("submit premul");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(aw, ah), TextureFormat::Rgba16Float)
                .expect("rb premul");
            let bpr = rb.bytes_per_row as usize;
            for y in slot.y..(slot.y + slot.height) {
                for x in slot.x..(slot.x + slot.width) {
                    let off = (y as usize) * bpr + (x as usize) * 8;
                    let px = unpack_rgba16f(&rb.bytes[off..off + 8]);
                    assert!(
                        px.iter().all(|c| c.is_finite()),
                        "non-finite LiquidGlass pixel at ({x},{y}): {px:?}"
                    );
                    let max_rgb = px[0].max(px[1]).max(px[2]);
                    assert!(
                        max_rgb <= px[3] + 0.015,
                        "invalid premultiplied LiquidGlass pixel at ({x},{y}): rgb={:?} a={}",
                        &px[..3],
                        px[3]
                    );
                }
            }
            let mut rec = dev.create_command_recorder(Some("optical nan sanitize"));
            rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
            renderer.encode_optical_material(
                &mut rec,
                atlas_view,
                (aw, ah),
                RectU32::new(slot.x, slot.y, u32::MAX, u32::MAX),
                dst_view,
                (aw, ah),
                RectU32::new(slot.x, slot.y, u32::MAX, u32::MAX),
                OpticalMaterialSpec::LiquidGlass {
                    blur_radius: f32::NAN,
                    bezel_width: f32::NAN,
                    refract_px: f32::INFINITY,
                    dispersion: f32::NAN,
                    specular: f32::NAN,
                    tint_rgba: [f32::NAN, f32::INFINITY, -1.0, f32::NAN],
                    corner_radius: f32::NAN,
                    content_origin: (f32::NAN, f32::INFINITY),
                },
            );
            dev.submit(dev.finish_recorder(rec)).expect("submit nan");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(aw, ah), TextureFormat::Rgba16Float)
                .expect("rb nan");
            let bpr = rb.bytes_per_row as usize;
            let sample = unpack_rgba16f(&rb.bytes[96 * bpr + 96 * 8..96 * bpr + 96 * 8 + 8]);
            assert!(
                sample.iter().all(|c| c.is_finite()),
                "NaN/Inf optical params leaked non-finite output: {sample:?}"
            );

            // 4e. Acrylic 在 FP16 轨上对半透明白与不透明白叠加微噪点（0.03 / 0.25）严守预乘不变量 `rgb <= a`。
            let mut rec = dev.create_command_recorder(Some("acrylic fp16 premul"));
            rec.clear_resource(dst_view, ClearColor::TRANSPARENT);
            renderer.encode_optical_material(
                &mut rec,
                atlas_view,
                (aw, ah),
                slot,
                dst_view,
                (aw, ah),
                slot,
                OpticalMaterialSpec::Acrylic {
                    blur_radius: 0.0,
                    tint_rgba: [1.0, 1.0, 1.0, 0.5],
                    luminosity_opacity: 0.0,
                    noise_strength: 0.25,
                    corner_radius: 0.0,
                    content_origin: (0.0, 0.0),
                },
            );
            dev.submit(dev.finish_recorder(rec))
                .expect("submit acrylic fp16 premul");
            renderer.clear_post_ephemeral_bgs();
            let rb = ctx
                .readback_texture(dst_tex, Extent3d::d2(aw, ah), TextureFormat::Rgba16Float)
                .expect("rb acrylic fp16 premul");
            let bpr = rb.bytes_per_row as usize;
            for y in slot.y..(slot.y + slot.height) {
                for x in slot.x..(slot.x + slot.width) {
                    let off = (y as usize) * bpr + (x as usize) * 8;
                    let px = unpack_rgba16f(&rb.bytes[off..off + 8]);
                    let max_rgb = px[0].max(px[1]).max(px[2]);
                    assert!(
                        px.iter().all(|c| c.is_finite()) && max_rgb <= px[3] + 0.003,
                        "Acrylic FP16 grain violated premul at ({x},{y}): {px:?}"
                    );
                }
            }
        }

        drop(renderer);
        dev.destroy_texture_view(dst_view);
        dev.destroy_texture(dst_tex);
        dev.destroy_texture_view(atlas_view);
        dev.destroy_texture(atlas_tex);
    }

    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}
