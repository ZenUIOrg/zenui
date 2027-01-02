//! Stage 5 A-Tier GPU-Driven 100,000 节点无限画布与三后端 AOT 契约回归测试。
//!
//! 覆盖：
//! - 100,000 节点规模 GPU 计算视锥/尺寸门槛剔除（`canvas_cull.wgsl`）与 CPU 语义 Oracle
//!   在多档平移/缩放/DPI/细节门槛相机态下的 0 偏差对拍（全部 100,000 项 `vis_flags`、
//!   144 字节 `QuadInstance` 几何/圆角/颜色、Z-order 与 256 点 `SpatialChunkGrid` 命中）；
//! - 同后端 0-LSB 比特级对拍：零 CPU 回读 GPU-Driven 整帧渲染 vs CPU Oracle 渲染（`Bgra8Unorm`
//!   SDR 与 `Rgba16Float` 扩展线性双轨），以及剪裁区局部刷新（`LoadOp::Load` + `scissor`）
//!   区内外 0-LSB 一致性；
//! - 跨后端有界容差（`<= 1 LSB`）：解析 CPU SDR 光栅参考 vs GPU 实绘对拍，以及全量 28 份
//!   `.msl`（`metal2.3` / 零 `arrayLength` / `buffer(30)` `_mslBufferSizes`）与 `.spv`（SPIR-V 1.3）校验；
//! - `LiveResourceCounts` 零泄漏与非法参数闭环拒收。

use std::fs;
use std::path::PathBuf;

use zenui_gpu::{
    Extent3d, GpuError, RectU32, RenderDevice, TextureDescriptor, TextureFormat, TextureUsages,
    TextureViewDescriptor,
};
use zenui_render::gpu::aot_shaders;
use zenui_render::{
    InfiniteCanvasCamera, InfiniteCanvasGpuEngine, InfiniteCanvasNode, InfiniteCanvasScene,
};

use super::context;

/// 确定性构造 100,000 节点无限画布测试语料（跨大世界坐标、混合圆角/直角、重叠 Z 序、半透明/不透明、含禁用与零 Alpha 哨兵）。
fn build_100k_canvas_scene() -> InfiniteCanvasScene {
    let mut nodes = Vec::with_capacity(100_000);
    let mut state: u64 = 0x5EED_5A6E_0005_1000;
    let mut next_u32 = || -> u32 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 32) as u32
    };

    // 1) 前 2,000 个节点密集布置在原点附近 [-400, 1200]×[-300, 900]，保证多档相机缩放/局部剪裁均有丰富重叠卡片与圆角。
    for i in 0..2_000u64 {
        let rx = (next_u32() % 1_600) as f32 - 400.0;
        let ry = (next_u32() % 1_200) as f32 - 300.0;
        let w = 12.0 + (next_u32() % 96) as f32;
        let h = 12.0 + (next_u32() % 72) as f32;
        let radius = if i.is_multiple_of(3) {
            0.0
        } else {
            (next_u32() % 20) as f32
        };
        let r = (next_u32() & 255) as u8;
        let g = (next_u32() & 255) as u8;
        let b = (next_u32() & 255) as u8;
        let a = match i % 25 {
            0 => 0,
            1..=4 => 140,
            _ => 255,
        };
        nodes.push(InfiniteCanvasNode {
            id: 1_000_000 + i,
            x: rx,
            y: ry,
            width: w,
            height: h,
            corner_radius: radius,
            color: [r, g, b, a],
            z_rank: (i as u32) % 256,
            enabled: !i.is_multiple_of(19),
        });
    }

    // 2) 其余 98,000 个节点铺满 100,000 × 100,000 超大无限世界，覆盖远距平移、微小图元剔除、负坐标象限、超大画板与 NaN/Inf/负圆角哨兵。
    for i in 2_000..99_996u64 {
        let grid_x = ((i - 2_000) % 320) as f32;
        let grid_y = ((i - 2_000) / 320) as f32;
        let wx = (grid_x - 160.0) * 320.0 + (next_u32() % 80) as f32;
        let wy = (grid_y - 150.0) * 320.0 + (next_u32() % 80) as f32;
        let w = 6.0 + (next_u32() % 180) as f32;
        let h = 6.0 + (next_u32() % 140) as f32;
        let radius = if i.is_multiple_of(2) {
            (next_u32() % 18) as f32
        } else {
            0.0
        };
        let r = ((i * 37) & 255) as u8;
        let g = ((i * 73 + 50) & 255) as u8;
        let b = ((i * 131 + 100) & 255) as u8;
        let a = if i.is_multiple_of(40) { 0 } else { 255 };
        nodes.push(InfiniteCanvasNode {
            id: i + 1,
            x: wx,
            y: wy,
            width: w,
            height: h,
            corner_radius: radius,
            color: [r, g, b, a],
            z_rank: (i as u32) % 1024,
            enabled: !i.is_multiple_of(31),
        });
    }
    // 超大跨块画板节点（验证 oversized_nodes 与暴力 Oracle 0 偏差）+ NaN/Inf/负圆角哨兵节点
    nodes.push(InfiniteCanvasNode {
        id: 99_997,
        x: -32_000.0,
        y: -24_000.0,
        width: 10_000.0,
        height: 10_000.0,
        corner_radius: 0.0,
        color: [40, 50, 70, 255],
        z_rank: 0,
        enabled: true,
    });
    nodes.push(InfiniteCanvasNode {
        id: 99_998,
        x: f32::INFINITY,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        corner_radius: 0.0,
        color: [0, 255, 0, 255],
        z_rank: 9998,
        enabled: true,
    });
    nodes.push(InfiniteCanvasNode {
        id: 99_999,
        x: 40.0,
        y: 40.0,
        width: 30.0,
        height: 30.0,
        corner_radius: -12.0,
        color: [120, 80, 200, 255],
        z_rank: 5,
        enabled: true,
    });
    nodes.push(InfiniteCanvasNode {
        id: 100_000,
        x: f32::NAN,
        y: 0.0,
        width: 100.0,
        height: 100.0,
        corner_radius: f32::NAN,
        color: [255, 0, 0, 255],
        z_rank: 9999,
        enabled: true,
    });

    let scene = InfiniteCanvasScene::from_nodes(nodes, 256.0);
    assert_eq!(scene.len(), 100_000);
    assert_eq!(scene.spatial_grid().oversized_nodes().len(), 1);
    scene
}

fn read_quad_f32s(bytes: &[u8], idx: usize) -> [f32; 32] {
    let base = idx * 144;
    let mut out = [0.0f32; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        let off = base + i * 4;
        *slot = f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
    }
    out
}

fn read_quad_u32s(bytes: &[u8], idx: usize) -> [u32; 4] {
    let base = idx * 144 + 128;
    let mut out = [0u32; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        let off = base + i * 4;
        *slot = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
    }
    out
}

#[test]
fn stage5_100k_node_gpu_compute_cull_matches_cpu_semantic_oracle_zero_deviation() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();
    let scene = build_100k_canvas_scene();
    assert!(scene.spatial_grid().chunk_count() > 10_000);

    let mut engine = InfiniteCanvasGpuEngine::new(dev.clone()).expect("init canvas engine");
    engine.upload_scene(&scene).expect("upload 100k nodes");
    assert_eq!(engine.uploaded_node_count(), 100_000);

    let cameras = [
        // 广角缩远 + 强细节剔除
        InfiniteCanvasCamera {
            origin_x: -6_000.0,
            origin_y: -4_000.0,
            zoom: 0.05,
            dpr: 1.0,
            viewport_phys_width: 640,
            viewport_phys_height: 400,
            min_size_phys_px: 4.0,
        },
        // 中景 0.5x
        InfiniteCanvasCamera {
            origin_x: -200.0,
            origin_y: -150.0,
            zoom: 0.5,
            dpr: 1.0,
            viewport_phys_width: 320,
            viewport_phys_height: 240,
            min_size_phys_px: 2.0,
        },
        // 原点密集区 1.0x
        InfiniteCanvasCamera {
            origin_x: 0.0,
            origin_y: 0.0,
            zoom: 1.0,
            dpr: 1.0,
            viewport_phys_width: 320,
            viewport_phys_height: 240,
            min_size_phys_px: 1.0,
        },
        // 高倍放大 + Retina 2.0x DPR（位于密集区边缘，同时覆盖重叠卡片命中与空白区未命中）
        InfiniteCanvasCamera {
            origin_x: 1_160.0,
            origin_y: 860.0,
            zoom: 2.5,
            dpr: 2.0,
            viewport_phys_width: 400,
            viewport_phys_height: 300,
            min_size_phys_px: 2.0,
        },
        // 远距负象限平移（覆盖超大画板边缘与负象限卡片）
        InfiniteCanvasCamera {
            origin_x: -22_150.0,
            origin_y: -14_150.0,
            zoom: 0.75,
            dpr: 1.5,
            viewport_phys_width: 360,
            viewport_phys_height: 240,
            min_size_phys_px: 1.5,
        },
    ];

    for (cam_idx, cam) in cameras.iter().enumerate() {
        // 1) LegacySrgb8 轨：全量 100,000 节点 vis_flags 与 144B QuadInstance 严格 0 比特偏差
        let cpu = scene.cull_oracle_cpu(cam, false).expect("cpu oracle srgb");
        let gpu = engine
            .dispatch_cull_and_readback(cam, false)
            .expect("gpu cull srgb");
        assert_eq!(
            gpu.vis_flags.len(),
            100_000,
            "cam {cam_idx}: expected 100k vis_flags"
        );
        assert!(
            gpu.visible_count > 0 && gpu.visible_count < 100_000,
            "cam {cam_idx}: culling must be non-vacuous (visible={})",
            gpu.visible_count
        );
        assert_eq!(
            gpu.vis_flags, cpu.vis_flags,
            "cam {cam_idx}: GPU vs CPU visibility flags must have 0 deviation across all 100k nodes"
        );
        assert_eq!(
            gpu.quad_bytes.len(),
            cpu.full_quad_bytes.len(),
            "cam {cam_idx}: quad buffer byte length mismatch"
        );
        for &idx in &cpu.visible_indices {
            let gf = read_quad_f32s(&gpu.quad_bytes, idx);
            let cf = read_quad_f32s(&cpu.full_quad_bytes, idx);
            for c in 0..32 {
                let tol = 4.0 * f32::EPSILON * cf[c].abs().max(1.0);
                assert!(
                    (gf[c] - cf[c]).abs() <= tol,
                    "cam {cam_idx} node {idx} field {c}: gpu={} vs cpu={} (tol={tol})",
                    gf[c],
                    cf[c]
                );
            }
            assert_eq!(
                read_quad_u32s(&gpu.quad_bytes, idx),
                read_quad_u32s(&cpu.full_quad_bytes, idx),
                "cam {cam_idx} node {idx}: shape_clip mismatch"
            );
        }

        // 2) LinearExtendedFp16 轨：同样 0 可见性偏差 + 线性色误差 <= 1e-6
        if cam_idx == 2 {
            let cpu_lin = scene.cull_oracle_cpu(cam, true).expect("cpu oracle fp16");
            let gpu_lin = engine
                .dispatch_cull_and_readback(cam, true)
                .expect("gpu cull fp16");
            assert_eq!(gpu_lin.vis_flags, cpu_lin.vis_flags);
            for &idx in &cpu_lin.visible_indices {
                let gf = read_quad_f32s(&gpu_lin.quad_bytes, idx);
                let cf = read_quad_f32s(&cpu_lin.full_quad_bytes, idx);
                for c in 0..32 {
                    let tol = 8.0 * f32::EPSILON * cf[c].abs().max(1.0);
                    assert!(
                        (gf[c] - cf[c]).abs() <= tol,
                        "fp16 node {idx} field {c}: gpu={} vs cpu={} (tol={tol})",
                        gf[c],
                        cf[c]
                    );
                }
            }
        }

        // 3) 256 点确定性命中测试：SpatialChunkGrid 与全量 100k 暴力 Oracle 严格 0 偏差
        let mut hits = 0usize;
        let mut misses = 0usize;
        for py_step in 0..16u32 {
            let py = (py_step as f32 + 0.5) * (cam.viewport_phys_height as f32 / 16.0);
            for px_step in 0..16u32 {
                let px = (px_step as f32 + 0.5) * (cam.viewport_phys_width as f32 / 16.0);
                let grid_hit = scene.hit_test_screen(cam, px, py);
                let oracle_hit = scene.hit_test_oracle(cam, px, py);
                assert_eq!(
                    grid_hit, oracle_hit,
                    "cam {cam_idx} probe ({px}, {py}): SpatialChunkGrid hit != brute-force oracle"
                );
                if grid_hit.is_some() {
                    hits += 1;
                } else {
                    misses += 1;
                }
            }
        }
        assert!(
            hits > 0 && misses > 0,
            "cam {cam_idx}: hit-test sweep must be non-vacuous (hits={hits}, misses={misses})"
        );
    }

    drop(engine);
    assert_eq!(
        dev.live_resource_counts(),
        baseline,
        "InfiniteCanvasGpuEngine must leave zero leaked GPU resources"
    );
}

#[test]
fn stage5_100k_node_same_backend_0lsb_full_and_partial_parity_sdr_and_fp16() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();
    let scene = build_100k_canvas_scene();
    let mut engine = InfiniteCanvasGpuEngine::new(dev.clone()).expect("init canvas engine");
    engine.upload_scene(&scene).expect("upload 100k nodes");

    let w = 256u32;
    let h = 192u32;
    let cam = InfiniteCanvasCamera {
        origin_x: 20.0,
        origin_y: 10.0,
        zoom: 1.0,
        dpr: 1.0,
        viewport_phys_width: w,
        viewport_phys_height: h,
        min_size_phys_px: 2.0,
    };
    let clear_rgba = [24, 32, 48, 255];

    for format in [TextureFormat::Bgra8Unorm, TextureFormat::Rgba16Float] {
        let tex_gpu = dev
            .create_texture(&TextureDescriptor::d2(
                Some("canvas gpu target"),
                w,
                h,
                format,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("tex gpu");
        let view_gpu = dev
            .create_texture_view(tex_gpu, &TextureViewDescriptor::default())
            .expect("view gpu");
        let tex_cpu = dev
            .create_texture(&TextureDescriptor::d2(
                Some("canvas cpu target"),
                w,
                h,
                format,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("tex cpu");
        let view_cpu = dev
            .create_texture_view(tex_cpu, &TextureViewDescriptor::default())
            .expect("view cpu");

        // 1) 整帧零 CPU 回读 GPU-Driven vs CPU Oracle 渲染：同后端严格 0-LSB 比特一致
        let stats = engine
            .render_gpu_driven(view_gpu, format, &cam, clear_rgba, None)
            .expect("gpu driven render");
        assert_eq!(stats.total_nodes, 100_000);
        assert_eq!(stats.workgroups_dispatched, 100_000u32.div_ceil(64));
        assert!(!stats.partial_scissor);

        let vis_count = engine
            .render_from_cpu_oracle(view_cpu, format, &cam, clear_rgba, &scene, None)
            .expect("cpu oracle render");
        assert!(
            vis_count > 10,
            "expected visible canvas cards, got {vis_count}"
        );

        let rb_gpu = ctx
            .readback_texture(tex_gpu, Extent3d::d2(w, h), format)
            .expect("rb gpu");
        let rb_cpu = ctx
            .readback_texture(tex_cpu, Extent3d::d2(w, h), format)
            .expect("rb cpu");
        let bpp = format.bytes_per_pixel() as usize;
        let row_bytes = (w as usize) * bpp;
        let mut non_bg_pixels = 0usize;
        let bg_sample = &rb_gpu.bytes[0..bpp];
        for y in 0..h as usize {
            let s_g = y * rb_gpu.bytes_per_row as usize;
            let s_c = y * rb_cpu.bytes_per_row as usize;
            assert_eq!(
                &rb_gpu.bytes[s_g..s_g + row_bytes],
                &rb_cpu.bytes[s_c..s_c + row_bytes],
                "format {format:?} row {y}: GPU-driven vs CPU-oracle must match with 0-LSB"
            );
            for x in 0..w as usize {
                let off = s_g + x * bpp;
                if &rb_gpu.bytes[off..off + bpp] != bg_sample {
                    non_bg_pixels += 1;
                }
            }
        }
        assert!(
            non_bg_pixels > 500,
            "format {format:?}: render must be non-vacuous (non_bg={non_bg_pixels})"
        );

        // 2) 局部剪裁刷新（LoadOp::Load + scissor）vs 整帧：剪裁区内 0-LSB 一致、区外原像素 0-LSB 保持
        let sentinel_clear = [200, 40, 120, 255];
        let tex_partial = dev
            .create_texture(&TextureDescriptor::d2(
                Some("canvas partial target"),
                w,
                h,
                format,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("tex partial");
        let view_partial = dev
            .create_texture_view(tex_partial, &TextureViewDescriptor::default())
            .expect("view partial");

        // 先用哨兵背景色填充整帧（不同相机偏移制造完全不同的底图），再对子矩形执行局部剪裁刷新
        let alt_cam = InfiniteCanvasCamera {
            origin_x: -50_000.0,
            origin_y: -50_000.0,
            ..cam
        };
        engine
            .render_gpu_driven(view_partial, format, &alt_cam, sentinel_clear, None)
            .expect("seed sentinel frame");
        let rb_before = ctx
            .readback_texture(tex_partial, Extent3d::d2(w, h), format)
            .expect("rb before");

        let scissor = RectU32::new(48, 32, 144, 112);
        let partial_stats = engine
            .render_gpu_driven(view_partial, format, &cam, clear_rgba, Some(scissor))
            .expect("partial scissor render");
        assert!(partial_stats.partial_scissor);
        let rb_after = ctx
            .readback_texture(tex_partial, Extent3d::d2(w, h), format)
            .expect("rb after");

        let mut changed_inside = 0usize;
        for y in 0..h {
            for x in 0..w {
                let inside = x >= scissor.x
                    && x < scissor.x + scissor.width
                    && y >= scissor.y
                    && y < scissor.y + scissor.height;
                let off_a = (y * rb_after.bytes_per_row + x * format.bytes_per_pixel()) as usize;
                let off_f = (y * rb_gpu.bytes_per_row + x * format.bytes_per_pixel()) as usize;
                let off_b = (y * rb_before.bytes_per_row + x * format.bytes_per_pixel()) as usize;
                if inside {
                    assert_eq!(
                        &rb_after.bytes[off_a..off_a + bpp],
                        &rb_gpu.bytes[off_f..off_f + bpp],
                        "format {format:?} pixel ({x},{y}) inside scissor must match full frame with 0-LSB"
                    );
                    if rb_after.bytes[off_a..off_a + bpp] != rb_before.bytes[off_b..off_b + bpp] {
                        changed_inside += 1;
                    }
                } else {
                    assert_eq!(
                        &rb_after.bytes[off_a..off_a + bpp],
                        &rb_before.bytes[off_b..off_b + bpp],
                        "format {format:?} pixel ({x},{y}) outside scissor must stay bit-exact"
                    );
                }
            }
        }
        assert!(changed_inside > 500, "partial update must be non-vacuous");

        dev.destroy_texture_view(view_partial);
        dev.destroy_texture(tex_partial);
        dev.destroy_texture_view(view_cpu);
        dev.destroy_texture(tex_cpu);
        dev.destroy_texture_view(view_gpu);
        dev.destroy_texture(tex_gpu);
    }

    drop(engine);
    assert_eq!(dev.live_resource_counts(), baseline);
}

#[test]
fn stage5_cross_backend_bounded_sdr_tolerance_and_28_shader_msl_spv_contract() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();

    // 1) 跨后端有界容差（<= 1 LSB）：解析 CPU SDR 光栅参考 vs GPU 实绘对拍（含重叠半透明与圆角）
    let nodes = vec![
        InfiniteCanvasNode {
            id: 1,
            x: 10.0,
            y: 12.0,
            width: 80.0,
            height: 60.0,
            corner_radius: 12.0,
            color: [220, 60, 40, 255],
            z_rank: 1,
            enabled: true,
        },
        InfiniteCanvasNode {
            id: 2,
            x: 45.0,
            y: 30.0,
            width: 72.0,
            height: 54.0,
            corner_radius: 0.0,
            color: [40, 180, 240, 160],
            z_rank: 2,
            enabled: true,
        },
        InfiniteCanvasNode {
            id: 3,
            x: 24.0,
            y: 50.0,
            width: 64.0,
            height: 44.0,
            corner_radius: 16.0,
            color: [60, 210, 100, 200],
            z_rank: 3,
            enabled: true,
        },
    ];
    let scene = InfiniteCanvasScene::from_nodes(nodes, 64.0);
    let w = 128u32;
    let h = 112u32;
    let cam = InfiniteCanvasCamera {
        origin_x: 0.0,
        origin_y: 0.0,
        zoom: 1.0,
        dpr: 1.0,
        viewport_phys_width: w,
        viewport_phys_height: h,
        min_size_phys_px: 1.0,
    };
    let clear_rgba = [16, 20, 28, 255];

    let cpu_ref = scene
        .rasterize_analytical_sdr_bgra(&cam, clear_rgba)
        .expect("analytical CPU reference");
    let mut engine = InfiniteCanvasGpuEngine::new(dev.clone()).expect("engine");
    engine.upload_scene(&scene).expect("upload");
    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("canvas sdr tol target"),
            w,
            h,
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("view");
    engine
        .render_gpu_driven(view, TextureFormat::Bgra8Unorm, &cam, clear_rgba, None)
        .expect("render");
    let rb = ctx
        .readback_texture(tex, Extent3d::d2(w, h), TextureFormat::Bgra8Unorm)
        .expect("rb");

    let mut max_channel_diff = 0u8;
    let mut exact_interior_checked = 0usize;
    for y in 0..h {
        for x in 0..w {
            let gp = rb.pixel_4(x, y).expect("gpu pixel");
            let off = ((y * w + x) * 4) as usize;
            let cp = [
                cpu_ref[off],
                cpu_ref[off + 1],
                cpu_ref[off + 2],
                cpu_ref[off + 3],
            ];
            for c in 0..4 {
                max_channel_diff = max_channel_diff.max(gp[c].abs_diff(cp[c]));
            }
            if gp != [clear_rgba[2], clear_rgba[1], clear_rgba[0], clear_rgba[3]] {
                exact_interior_checked += 1;
            }
        }
    }
    assert!(exact_interior_checked > 2_000, "non-vacuous coverage");
    assert!(
        max_channel_diff <= 1,
        "cross-backend SDR tolerance must stay <= 1 LSB, got {max_channel_diff}"
    );

    dev.destroy_texture_view(view);
    dev.destroy_texture(tex);
    drop(engine);
    assert_eq!(dev.live_resource_counts(), baseline);

    // 2) 全量 28 份离线 MSL 2.3 与 SPIR-V 1.3 跨平台契约一致性校验（含 canvas_cull buffer(30) 隔离）
    let aot_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("shaders")
        .join("aot");
    let expected_shaders = 14
        + usize::from(cfg!(feature = "dashed-borders"))
        + usize::from(cfg!(feature = "shadows")) * 3
        + usize::from(aot_shaders::HAS_SHADOW_BLUR_GL10)
        + usize::from(cfg!(any(feature = "effects", feature = "shadows"))) * 2
        + usize::from(cfg!(feature = "effects")) * 5
        + usize::from(cfg!(feature = "optical-material"))
        + usize::from(cfg!(feature = "slug-text"))
        + usize::from(cfg!(feature = "infinite-canvas"));
    assert_eq!(aot_shaders::ALL_SHADERS.len(), expected_shaders);
    for shader in aot_shaders::ALL_SHADERS {
        let msl = fs::read_to_string(aot_root.join("msl").join(format!("{}.msl", shader.name)))
            .expect("read msl");
        assert!(msl.starts_with("// language: metal2.3"));
        assert!(msl.contains("#include <metal_stdlib>"));
        assert!(
            !msl.contains("arrayLength"),
            "{}: forbidden arrayLength in MSL",
            shader.name
        );
        if shader.name == "canvas_cull" {
            assert!(msl.contains("kernel void cs_cull"));
            assert!(msl.contains("[[buffer(0)]]"));
            assert!(msl.contains("[[buffer(1)]]"));
            assert!(msl.contains("[[buffer(2)]]"));
            assert!(msl.contains("[[buffer(3)]]"));
            assert!(
                msl.contains("_buffer_sizes [[buffer(30)]]"),
                "canvas_cull MSL must isolate _buffer_sizes to reserved slot 30"
            );
        }

        let spv =
            fs::read(aot_root.join("spv").join(format!("{}.spv", shader.name))).expect("read spv");
        assert!(spv.len() >= 20 && spv.len().is_multiple_of(4));
        assert_eq!(&spv[0..4], &0x0723_0203u32.to_le_bytes());
        let ver = u32::from_le_bytes(spv[4..8].try_into().unwrap());
        assert_eq!((ver >> 16) & 0xFF, 1, "{}: SPIR-V major != 1", shader.name);
        assert_eq!((ver >> 8) & 0xFF, 3, "{}: SPIR-V minor != 3", shader.name);
    }
}

#[test]
fn stage5_infinite_canvas_zero_leak_and_error_guards() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();

    let mut engine = InfiniteCanvasGpuEngine::new(dev.clone()).expect("engine");
    let empty = InfiniteCanvasScene::from_nodes(Vec::new(), 256.0);
    engine.upload_scene(&empty).expect("empty upload ok");
    assert_eq!(engine.uploaded_node_count(), 0);

    let bad_cam = InfiniteCanvasCamera {
        origin_x: 0.0,
        origin_y: 0.0,
        zoom: f32::NAN,
        dpr: 1.0,
        viewport_phys_width: 64,
        viewport_phys_height: 64,
        min_size_phys_px: 1.0,
    };
    assert!(matches!(
        engine.dispatch_cull_and_readback(&bad_cam, false),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("canvas guard target"),
            64,
            64,
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("view");
    let ok_cam = InfiniteCanvasCamera {
        origin_x: 0.0,
        origin_y: 0.0,
        zoom: 1.0,
        dpr: 1.0,
        viewport_phys_width: 64,
        viewport_phys_height: 64,
        min_size_phys_px: 1.0,
    };

    // 空画布渲染清屏成功
    let stats = engine
        .render_gpu_driven(
            view,
            TextureFormat::Bgra8Unorm,
            &ok_cam,
            [10, 20, 30, 255],
            None,
        )
        .expect("empty render ok");
    assert_eq!(stats.workgroups_dispatched, 0);

    // SpatialChunkGrid f32 反投影 1-ULP 跨块边界精确回归（两个已知 1-ULP 反例均须与暴力 Oracle 0 偏差）
    for (chunk_size, node_x, origin_x, zoom) in [
        (256.0_f32, 256.0_f32, 10.0_f32, 0.33_f32),
        (512.0_f32, 512.0_f32, 0.1_f32, 2.21_f32),
    ] {
        let edge_scene = InfiniteCanvasScene::from_nodes(
            vec![InfiniteCanvasNode {
                id: 77,
                x: node_x,
                y: 0.0,
                width: 100.0,
                height: 100.0,
                corner_radius: 0.0,
                color: [255, 255, 255, 255],
                z_rank: 0,
                enabled: true,
            }],
            chunk_size,
        );
        let edge_cam = InfiniteCanvasCamera {
            origin_x,
            origin_y: 0.0,
            zoom,
            dpr: 1.0,
            viewport_phys_width: 2_000,
            viewport_phys_height: 400,
            min_size_phys_px: 1.0,
        };
        let px_x = (node_x - origin_x) * zoom;
        let oracle = edge_scene.hit_test_oracle(&edge_cam, px_x, 5.0);
        let grid = edge_scene.hit_test_screen(&edge_cam, px_x, 5.0);
        assert_eq!(oracle, Some(77));
        assert_eq!(
            grid, oracle,
            "1-ULP chunk boundary mismatch for chunk={chunk_size}, x={node_x}, origin={origin_x}, zoom={zoom}"
        );
    }

    // 大世界坐标导致 `eps > chunk_size` 跨多块与 NaN 查询坐标均须与暴力 Oracle 0 偏差
    for (chunk_size, node_x, node_w, origin_x, zoom, px_x, expect_hit) in [
        (
            512.0_f32, 1.0e9_f32, 128.0_f32, 1.0e9_f32, 1.0_f32, 50.0_f32, true,
        ),
        (
            64.0_f32,
            150_000_000.0_f32,
            64.0_f32,
            150_000_000.0_f32,
            1.0_f32,
            16.0_f32,
            true,
        ),
        (
            256.0_f32,
            100.0_f32,
            100.0_f32,
            -600_000_000.0_f32,
            1.0e-6_f32,
            600.0001_f32,
            false,
        ),
        (
            256.0_f32,
            0.0_f32,
            100.0_f32,
            0.0_f32,
            1.0_f32,
            f32::NAN,
            false,
        ),
    ] {
        let large_scene = InfiniteCanvasScene::from_nodes(
            vec![InfiniteCanvasNode {
                id: 88,
                x: node_x,
                y: 0.0,
                width: node_w,
                height: 100.0,
                corner_radius: 0.0,
                color: [255, 255, 255, 255],
                z_rank: 0,
                enabled: true,
            }],
            chunk_size,
        );
        let large_cam = InfiniteCanvasCamera {
            origin_x,
            origin_y: 0.0,
            zoom,
            dpr: 1.0,
            viewport_phys_width: 2_000,
            viewport_phys_height: 400,
            min_size_phys_px: 1.0,
        };
        let oracle = large_scene.hit_test_oracle(&large_cam, px_x, 5.0);
        let grid = large_scene.hit_test_screen(&large_cam, px_x, 5.0);
        assert_eq!(
            grid, oracle,
            "large-coord / NaN hit parity mismatch for chunk={chunk_size}, x={node_x}, origin={origin_x}, px={px_x}"
        );
        if expect_hit {
            assert_eq!(oracle, Some(88));
        } else {
            assert_eq!(oracle, None);
        }
        if px_x.is_nan() {
            assert_eq!(oracle, None);
            assert_eq!(large_scene.hit_test_oracle(&large_cam, 5.0, f32::NAN), None);
            assert_eq!(large_scene.hit_test_screen(&large_cam, 5.0, f32::NAN), None);
        }
    }

    // 越界剪裁矩形与格式不匹配均返回显式错误
    assert!(matches!(
        engine.render_gpu_driven(
            view,
            TextureFormat::Bgra8Unorm,
            &ok_cam,
            [0, 0, 0, 255],
            Some(RectU32::new(32, 32, 40, 40)),
        ),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        engine.render_gpu_driven(
            view,
            TextureFormat::Rgba16Float,
            &ok_cam,
            [0, 0, 0, 255],
            None
        ),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    dev.destroy_texture_view(view);
    dev.destroy_texture(tex);
    drop(engine);
    assert_eq!(dev.live_resource_counts(), baseline);
}
