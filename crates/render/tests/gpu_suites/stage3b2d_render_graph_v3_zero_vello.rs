//! Stage 3B-2D 门禁验证：零 `vello_gpu` 对等门禁、Render-Graph v3 整帧单提交、单调 Uniform
//! 竞技场溢块退役保活，以及零全屏 `PersistentTarget::scratch` 原位硬件裁剪局部更新 0-LSB 对等性。

use std::time::Duration;

use zenui::prelude::*;
use zenui_render::zenui_gpu::{
    Extent3d, LiveResourceCounts, RenderDevice, TextureDescriptor, TextureFormat, TextureUsages,
    TextureViewDescriptor,
};
use zenui_render::{
    GpuContext, GpuRenderer, InteractionPaths, PaintCache, PersistentTarget, RenderTargetConfig,
    Scene, SceneCache, SceneEnv, Viewport,
};

use super::context;

fn render_via_recorder_rgba(
    ctx: &GpuContext,
    renderer: &mut GpuRenderer,
    scene: &Scene,
    w: u16,
    h: u16,
) -> (Vec<u8>, u64) {
    let device = ctx.backend_device();
    let tex = device
        .create_texture(&TextureDescriptor::d2(
            Some("stage3b2d target"),
            u32::from(w),
            u32::from(h),
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target tex");
    let view = device
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("target view");
    let before = device.submit_count();
    let mut rec = device.create_command_recorder(Some("stage3b2d single submit"));
    renderer
        .render_with_recorder(scene, view, &mut rec)
        .expect("render via recorder");
    let cmd = device.finish_recorder(rec);
    device.submit(cmd).expect("submit single frame");
    let submits = device.submit_count() - before;

    let rb = device
        .readback_texture(
            tex,
            Extent3d::d2(u32::from(w), u32::from(h)),
            TextureFormat::Bgra8Unorm,
        )
        .expect("readback");
    device.destroy_texture_view(view);
    device.destroy_texture(tex);

    let mut rgba = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            let p = rb.pixel_4(x, y).expect("pixel");
            rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    (rgba, submits)
}

fn px_rgba(buf: &[u8], w: u16, x: u16, y: u16) -> [u8; 4] {
    let i = (usize::from(y) * usize::from(w) + usize::from(x)) * 4;
    [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
}

#[test]
fn stage3b2d_single_submit_render_graph_v3_filter_mask_backdrop_and_zero_leak() {
    let Some(ctx) = context() else {
        return;
    };
    let device = ctx.backend_device().clone();
    let (w, h) = (360_u16, 220_u16);

    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 360px; height: 220px; background-color: #ffffff; position: relative">
                    // 鲜明双色背景条带，供 `backdrop-filter` 采样验证模糊混合。
                    <view style="position: absolute; left: 0px; top: 0px; width: 180px; height: 220px; background-color: #dc2626" />
                    <view style="position: absolute; left: 180px; top: 0px; width: 180px; height: 220px; background-color: #2563eb" />

                    // 1. 嵌套 CSS `filter: blur + drop-shadow + brightness`
                    <view style="position: absolute; left: 16px; top: 16px; width: 96px; height: 64px; filter: drop-shadow(6px 6px 2px rgba(0, 0, 0, 0.6))">
                        <view style="width: 64px; height: 48px; background-color: #22c55e; filter: blur(2px) brightness(1.1)" />
                    </view>

                    // 2. 多图层 CSS `mask-image`（`luminance` + `subtract`）
                    <view style="position: absolute; left: 16px; top: 112px; width: 96px; height: 80px; background-color: #facc15; mask-image: linear-gradient(90deg, #ffffff 0%, #ffffff 100%), linear-gradient(90deg, #000000 0%, #ffffff 100%); mask-mode: luminance, luminance; mask-composite: subtract" />

                    // 3. 隔离透传 `mix-blend-mode` + 内层 `backdrop-filter: blur(4px)`
                    <view style="position: absolute; left: 136px; top: 20px; width: 196px; height: 176px; isolation: isolate; position: relative">
                        <view style="position: absolute; left: 8px; top: 8px; width: 160px; height: 52px; background-color: rgba(255, 255, 255, 0.2); backdrop-filter: blur(4px); border-radius: 10px" />
                        <view style="position: absolute; left: 16px; top: 84px; width: 140px; height: 72px; background-color: #22c55e; mix-blend-mode: multiply" />
                        <view style="position: absolute; left: 56px; top: 100px; width: 112px; height: 48px; background-color: rgba(255, 255, 255, 0.15); backdrop-filter: blur(3px)" />
                    </view>
                </view>
            }
        })
        .expect("mount render graph v3 composite scene");

        let sc = Scene::build_with(
            &app.presentation().expect("snap"),
            Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp"),
            &SceneEnv::default(),
            &InteractionPaths::default(),
        )
        .expect("scene");

        let cfg =
            RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("cfg");
        let mut renderer = GpuRenderer::from_backend_device(device.clone(), cfg);

        let (rgba, submits) = render_via_recorder_rgba(&ctx, &mut renderer, &sc, w, h);
        assert_eq!(
            submits, 1,
            "full filter + multi-layer mask + passthrough backdrop-filter + mix-blend-mode frame must execute in EXACTLY 1 GPU submit, got {submits}"
        );

        // 验证 1：滤镜阴影偏移处 (83, 66) 被暗色阴影压暗（不再是纯红底 220）。
        let shadow_px = px_rgba(&rgba, w, 83, 66);
        assert!(
            shadow_px[0] < 180,
            "nested drop-shadow must darken red background at (83, 66), got {shadow_px:?}"
        );
        // 验证 2：多图层 luminance subtract 蒙版左侧保留更多黄色、右侧因减法蒙版显著衰减。
        let mask_left = px_rgba(&rgba, w, 24, 152);
        let mask_right = px_rgba(&rgba, w, 104, 152);
        assert!(
            mask_left[1] > mask_right[1] + 80,
            "luminance subtract mask must be much brighter yellow on left ({mask_left:?}) than right ({mask_right:?})"
        );
        // 验证 3：跨越红/蓝中线 x=180 的 `backdrop-filter: blur(4px)` 玻璃面板在交界处产生红蓝混合过渡。
        let glass_seam = px_rgba(&rgba, w, 180, 50);
        assert!(
            glass_seam[0] > 70 && glass_seam[2] > 70,
            "backdrop-filter across red/blue seam at (180, 50) must mix red & blue channels, got {glass_seam:?}"
        );

        // 第二帧稳态重放：确认单提交、零跨帧污染与退役块回收正常。
        let (rgba2, submits2) = render_via_recorder_rgba(&ctx, &mut renderer, &sc, w, h);
        assert_eq!(submits2, 1, "steady-state frame must stay single submit");
        assert_eq!(
            rgba, rgba2,
            "steady-state Render-Graph v3 frame must be bit-identical"
        );

        drop(renderer);
    }
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn stage3b2d_monotonic_uniform_arena_over_capacity_spill_in_single_submit() {
    let Some(ctx) = context() else {
        return;
    };
    let device = ctx.backend_device().clone();
    let (w, h) = (480_u16, 260_u16);

    {
        let mut app = Runtime::new();
        // 构造 18 个各自独立的高模糊滤镜盒，确保单帧 `FilterPipelines` 动态 Uniform 远超 16 KiB 初始容量，
        // 触发帧内多次溢块退役（retired_uniform_chunks），校验先序退役块与后序活跃块在单次提交内均像素精确。
        app.mount(|| {
            view! {
                <view style="width: 480px; height: 260px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 48px; height: 48px; background-color: #ff0000; filter: blur(6px) brightness(0.9)" />
                    <view style="position: absolute; left: 84px; top: 10px; width: 48px; height: 48px; background-color: #00ff00; filter: blur(6px) contrast(1.1)" />
                    <view style="position: absolute; left: 158px; top: 10px; width: 48px; height: 48px; background-color: #0000ff; filter: blur(6px) saturate(1.2)" />
                    <view style="position: absolute; left: 232px; top: 10px; width: 48px; height: 48px; background-color: #ff00ff; filter: blur(6px) brightness(0.95)" />
                    <view style="position: absolute; left: 306px; top: 10px; width: 48px; height: 48px; background-color: #00ffff; filter: blur(6px) contrast(1.05)" />
                    <view style="position: absolute; left: 380px; top: 10px; width: 48px; height: 48px; background-color: #ffff00; filter: blur(6px) saturate(0.9)" />

                    <view style="position: absolute; left: 10px; top: 96px; width: 48px; height: 48px; background-color: #dc2626; filter: blur(6px) drop-shadow(3px 3px 2px #000000)" />
                    <view style="position: absolute; left: 84px; top: 96px; width: 48px; height: 48px; background-color: #16a34a; filter: blur(6px) drop-shadow(3px 3px 2px #000000)" />
                    <view style="position: absolute; left: 158px; top: 96px; width: 48px; height: 48px; background-color: #2563eb; filter: blur(6px) drop-shadow(3px 3px 2px #000000)" />
                    <view style="position: absolute; left: 232px; top: 96px; width: 48px; height: 48px; background-color: #9333ea; filter: blur(6px) drop-shadow(3px 3px 2px #000000)" />
                    <view style="position: absolute; left: 306px; top: 96px; width: 48px; height: 48px; background-color: #0891b2; filter: blur(6px) drop-shadow(3px 3px 2px #000000)" />
                    <view style="position: absolute; left: 380px; top: 96px; width: 48px; height: 48px; background-color: #ca8a04; filter: blur(6px) drop-shadow(3px 3px 2px #000000)" />

                    <view style="position: absolute; left: 10px; top: 182px; width: 48px; height: 48px; background-color: #f97316; filter: blur(6px) sepia(0.3)" />
                    <view style="position: absolute; left: 84px; top: 182px; width: 48px; height: 48px; background-color: #14b8a6; filter: blur(6px) hue-rotate(20deg)" />
                    <view style="position: absolute; left: 158px; top: 182px; width: 48px; height: 48px; background-color: #ec4899; filter: blur(6px) opacity(0.9)" />
                    <view style="position: absolute; left: 232px; top: 182px; width: 48px; height: 48px; background-color: #8b5cf6; filter: blur(6px) grayscale(0.2)" />
                    <view style="position: absolute; left: 306px; top: 182px; width: 48px; height: 48px; background-color: #10b981; filter: blur(6px) invert(0.1)" />
                    <view style="position: absolute; left: 380px; top: 182px; width: 48px; height: 48px; background-color: #0ea5e9; filter: blur(6px) brightness(1.05)" />
                </view>
            }
        })
        .expect("mount 18 filter boxes");

        let sc = Scene::build_with(
            &app.presentation().expect("snap"),
            Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp"),
            &SceneEnv::default(),
            &InteractionPaths::default(),
        )
        .expect("scene");

        let cfg =
            RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("cfg");
        let mut renderer = GpuRenderer::from_backend_device(device.clone(), cfg);

        let (frame1, submits1) = render_via_recorder_rgba(&ctx, &mut renderer, &sc, w, h);
        assert_eq!(
            submits1, 1,
            "18-box over-capacity uniform spill frame must stay single submit, got {submits1}"
        );
        // 第 1 个（红色）与第 18 个（天蓝色）滤镜盒中心均须呈现对应主色调，且外沿均呈现柔和模糊光晕。
        let first_center = px_rgba(&frame1, w, 34, 34);
        assert!(
            first_center[0] > 180 && first_center[1] < 40 && first_center[2] < 40,
            "early spilled-chunk filter box #1 center must stay bright red, got {first_center:?}"
        );
        let last_center = px_rgba(&frame1, w, 404, 206);
        assert!(
            last_center[2] > 180 && last_center[0] < 80,
            "late active-chunk filter box #18 center must stay sky blue, got {last_center:?}"
        );

        // 第二帧应按上帧峰值预扩容一次性容纳全部 Uniform，且像素与首帧完全一致。
        let (frame2, submits2) = render_via_recorder_rgba(&ctx, &mut renderer, &sc, w, h);
        assert_eq!(submits2, 1);
        assert_eq!(
            frame1, frame2,
            "spilled first frame and pre-sized second frame must match bit-for-bit"
        );

        drop(renderer);
    }
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn stage3b2d_zero_scratch_scissored_partial_update_parity_for_layered_and_filtered_frames() {
    let Some(ctx) = context() else {
        return;
    };
    let device = ctx.backend_device().clone();
    let (w, h) = (320_u16, 200_u16);

    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 320px; height: 200px; background-color: #f8fafc; position: relative">
                    // A. 左上：Tier-1 内联多色标渐变 + 点线边框（无隔离层）
                    <view
                        aria:label="box-a-grad"
                        class="bg-[linear-gradient(90deg,#f59e0b,#8b5cf6,#06b6d4)] hover:bg-[linear-gradient(90deg,#ef4444,#3b82f6,#10b981)]"
                        style="position: absolute; left: 16px; top: 16px; width: 72px; height: 56px; border: 2px dotted #1e293b; border-radius: 10px"
                    />

                    // B. 中部：嵌套 `clip-path` + 隔离 `opacity` + `mix-blend-mode: multiply`（多隔离层 + R8 裁剪图集）
                    <view style="position: absolute; left: 112px; top: 20px; width: 88px; height: 76px; background-color: #fde047; clip-path: circle(42px at 44px 38px); opacity: 0.85; isolation: isolate">
                        <view
                            aria:label="box-b-multiply"
                            class="bg-[#16a34a] hover:bg-[#2563eb]"
                            style="position: absolute; left: 10px; top: 10px; width: 44px; height: 36px; mix-blend-mode: multiply"
                        />
                    </view>

                    // C. 右下：活跃 CSS `filter: blur + drop-shadow`（与左上/中部空间分离，构成多脏矩形）
                    <view
                        aria:label="box-c-filter"
                        class="bg-[#0ea5e9] hover:bg-[#ec4899]"
                        style="position: absolute; left: 224px; top: 112px; width: 56px; height: 48px; filter: blur(2px) drop-shadow(3px 3px 1px rgba(0, 0, 0, 0.5))"
                    />

                    // D. 静态锚点块（脏区外，确保零误擦除、零二次混合）
                    <view style="position: absolute; left: 16px; top: 120px; width: 64px; height: 56px; background-color: #0f172a; border-radius: 8px" />
                </view>
            }
        })
        .expect("mount zero-scratch partial parity scene");

        let snap = app.presentation().expect("snap");
        let id_a = snap.find_label("box-a-grad").expect("box a").id();
        let id_b = snap.find_label("box-b-multiply").expect("box b").id();
        let id_c = snap.find_label("box-c-filter").expect("box c").id();
        let vp = Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp");
        let env = SceneEnv::default();
        let mut sc_cache = SceneCache::new();
        let cfg =
            RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("cfg");
        let mut renderer = GpuRenderer::from_backend_device(device.clone(), cfg);
        let mut oracle_renderer = GpuRenderer::from_backend_device(device.clone(), cfg);
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();

        // 首帧冷全帧建立持久基线。
        let sc0 = Scene::build_cached(&snap, vp, &env, &InteractionPaths::default(), &mut sc_cache)
            .expect("sc0");
        {
            let before = device.submit_count();
            let mut rec = device.create_command_recorder(Some("zero-scratch frame0"));
            let st0 = renderer
                .render_prepared_persistent_with_recorder(
                    &sc0,
                    &mut paint,
                    &mut persistent,
                    &mut rec,
                )
                .expect("render frame0");
            device
                .submit(device.finish_recorder(rec))
                .expect("submit frame0");
            assert_eq!(device.submit_count() - before, 1);
            persistent.commit_submitted(1, !st0.partial_encode());
            paint.commit();
            assert!(!persistent.has_scratch_texture());
        }
        let mut prev_rb = device
            .readback_texture(
                persistent.texture_id().expect("persistent tex id"),
                Extent3d::d2(u32::from(w), u32::from(h)),
                TextureFormat::Bgra8Unorm,
            )
            .expect("readback frame0");

        // 连续 3 帧悬停切换：
        // - Step 1: 单脏矩形（A 渐变/点线）
        // - Step 2: 双分离脏矩形（A 还原 + B 嵌套 clip-path/opacity/multiply 隔离层）
        // - Step 3: 双分离脏矩形（B 还原 + C 活跃 CSS filter: blur + drop-shadow）
        struct PartialStep<'a> {
            name: &'a str,
            target_id: NodeId,
            min_rects: usize,
            changed_probes: &'a [(u32, u32)],
        }
        let steps = [
            PartialStep {
                name: "step1-inline-grad",
                target_id: id_a,
                min_rects: 1,
                changed_probes: &[(52, 44)],
            },
            PartialStep {
                name: "step2-grad+iso-multiply",
                target_id: id_b,
                min_rects: 2,
                changed_probes: &[(52, 44), (144, 48)],
            },
            PartialStep {
                name: "step3-iso-multiply+filter",
                target_id: id_c,
                min_rects: 2,
                changed_probes: &[(144, 48), (252, 136)],
            },
        ];

        for (idx, step) in steps.iter().enumerate() {
            let PartialStep {
                name: step_name,
                target_id,
                min_rects,
                changed_probes,
            } = *step;
            let paths =
                InteractionPaths::new(vec![target_id], Vec::new(), Vec::new(), idx as u64 + 1);
            sc_cache.advance(Duration::from_millis(16));
            let sc = Scene::build_cached(&snap, vp, &env, &paths, &mut sc_cache).expect(step_name);

            let before = device.submit_count();
            let mut rec = device.create_command_recorder(Some(step_name));
            let st = renderer
                .render_prepared_persistent_with_recorder(
                    &sc,
                    &mut paint,
                    &mut persistent,
                    &mut rec,
                )
                .expect(step_name);
            device.submit(device.finish_recorder(rec)).expect(step_name);
            assert_eq!(
                device.submit_count() - before,
                1,
                "{step_name} must complete in 1 submit"
            );
            assert!(
                st.damage().rects().len() >= min_rects,
                "{step_name}: expected >= {min_rects} disjoint dirty rects, got {:?}",
                st.damage().rects()
            );
            assert!(
                st.partial_encode(),
                "{step_name} must use damage-closed partial encode (full_rebuild={}, damage={:?})",
                st.full_rebuild(),
                st.damage(),
            );
            assert!(
                !persistent.has_scratch_texture(),
                "{step_name}: Render-Graph v3 layered/filtered partial encode must NEVER allocate a scratch texture"
            );
            persistent.commit_submitted(idx as u64 + 2, !st.partial_encode());
            paint.commit();

            let partial_rb = device
                .readback_texture(
                    persistent.texture_id().expect("persistent tex id"),
                    Extent3d::d2(u32::from(w), u32::from(h)),
                    TextureFormat::Bgra8Unorm,
                )
                .expect("readback persistent");
            for &(cx, cy) in changed_probes {
                assert_ne!(
                    prev_rb.pixel_4(cx, cy),
                    partial_rb.pixel_4(cx, cy),
                    "{step_name}: probe ({cx}, {cy}) must visibly update"
                );
            }

            let (oracle_rgba, oracle_submits) =
                render_via_recorder_rgba(&ctx, &mut oracle_renderer, &sc, w, h);
            assert_eq!(oracle_submits, 1);

            let mut max_diff = 0_u8;
            let mut worst = (0_u16, 0_u16, [0_u8; 4], [0_u8; 4]);
            for y in 0..h {
                for x in 0..w {
                    let p_bgra = partial_rb.pixel_4(u32::from(x), u32::from(y)).expect("px");
                    let p = [p_bgra[2], p_bgra[1], p_bgra[0], p_bgra[3]];
                    let o = px_rgba(&oracle_rgba, w, x, y);
                    for ch in 0..4 {
                        let d = p[ch].abs_diff(o[ch]);
                        if d > max_diff {
                            max_diff = d;
                            worst = (x, y, p, o);
                        }
                    }
                }
            }
            assert_eq!(
                max_diff, 0,
                "{step_name}: zero-scratch scissored partial frame must be 0-LSB bit-identical to full-frame oracle; worst at ({}, {}): partial={:?} oracle={:?}",
                worst.0, worst.1, worst.2, worst.3
            );
            prev_rb = partial_rb;
        }

        drop(persistent);
        drop(oracle_renderer);
        drop(renderer);
    }
    assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
}
