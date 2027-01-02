//! Stage 4B-2 端到端 GPU 回归验收测试：
//! 1. `Tier-1S` 0-LSB 整数物理像素滚动解耦 + `ScrollTileRing`（1×/2× 根滚动、元素滚动容器、
//!    覆盖式滚动条轨道剥离重绘、`FLIP_SEQUENTIAL` `full_clip_phys` 汇报与 6 类拒收门禁）；
//! 2. 广义 `NativeVisualPlan`（旋转离载 + HDR 视觉切片统一计划、锚定 `DCOMPOSITION_FRAME_STATISTICS`
//!    时钟求值器与离屏读回显式禁用离载省略）；
//! 3. `SurfaceLease` 零拷贝外部表面（`<canvas>` / 3D / 硬件视频全 Alpha/Orientation 模式、
//!    `source_crop` 半纹素零渗色、圆角裁剪、共享围栏同步、FP16 线性与纪元/LUID/失活拒收）；
//! 4. 条件根级纯深度整数内切核 Early-Z（凸圆角/超椭圆/斜角卡片 + 阴影 + 文本 0-LSB 逐像素等价、
//!    凹角排除、低过绘/回读特效/局部更新自动关闭与 `LiveResourceCounts::ZERO` 零泄漏）。

use zenui::prelude::*;
use zenui_presentation::{PresentationSnapshot, SnapshotNode};
use zenui_render::zenui_gpu::{
    ClearColor, ColorSpace, CommandRecorder, DeviceEpoch, Extent3d, ExternalAlphaMode,
    ExternalOrientation, ExternalSyncKind, ExternalTextureDesc, ExternalTextureHandle, RectU32,
    RenderDevice, SurfaceLease, TargetOpacityClass, TextureDescriptor, TextureFormat,
    TextureUsages, TextureViewDescriptor,
};
use zenui_render::{
    CompositorAnimation, EarlyZPolicy, ExternalSurfaceDraw, GpuRenderer, HdrOverlayCandidate,
    InteractionPaths, NativeVisualClockEpoch, NativeVisualRole, PaintCache, PersistentTarget,
    RenderTargetConfig, Scene, SceneCache, SceneEnv, ScrollDecoupleRejection, ScrollOffset,
    Viewport, VisualSlice, evaluate_spin_angle_at_clock,
};

use super::context;
use super::stage4b1_hdr_and_optical_materials::{pack_rgba16f, unpack_rgba16f, upload_tex};

fn unpack_readback(rb: &zenui_render::zenui_gpu::ReadbackPixels, w: u32, h: u32) -> Vec<u8> {
    let bpp = rb.format.bytes_per_pixel() as usize;
    let mut out = Vec::with_capacity((w as usize) * (h as usize) * bpp);
    for y in 0..h as usize {
        let row = y * (rb.bytes_per_row as usize);
        out.extend_from_slice(&rb.bytes[row..row + (w as usize) * bpp]);
    }
    out
}

fn render_fresh_full_frame(
    renderer: &mut GpuRenderer,
    scene: &Scene,
    w: u32,
    h: u32,
    format: TextureFormat,
) -> Vec<u8> {
    let dev = renderer.backend_device().clone();
    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4b2 ref full"),
            w,
            h,
            format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("ref tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("ref view");
    renderer.render_to_view(scene, view).expect("ref render");
    let rb = dev
        .readback_texture(tex, Extent3d::d2(w, h), format)
        .expect("ref readback");
    dev.destroy_texture_view(view);
    dev.destroy_texture(tex);
    unpack_readback(&rb, w, h)
}

fn readback_persistent(
    renderer: &GpuRenderer,
    persistent: &PersistentTarget,
    w: u32,
    h: u32,
    format: TextureFormat,
) -> Vec<u8> {
    let rb = renderer
        .backend_device()
        .readback_texture(
            persistent.texture_id().expect("persistent tex"),
            Extent3d::d2(w, h),
            format,
        )
        .expect("persistent readback");
    unpack_readback(&rb, w, h)
}

fn max_byte_diff(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| x.abs_diff(y))
        .max()
        .unwrap_or(0)
}

fn mount_snapshot(f: impl FnOnce() -> MountResult<MountPlan> + 'static) -> PresentationSnapshot {
    let mut app = Runtime::new();
    app.mount(f).expect("mount");
    app.presentation().expect("snapshot")
}

fn find_node_by_label(snap: &PresentationSnapshot, target: &str) -> NodeId {
    fn visit(node: &SnapshotNode, target: &str) -> Option<NodeId> {
        let SnapshotNode::Element(el) = node else {
            return None;
        };
        if el.semantics().label() == Some(target) {
            return Some(el.id());
        }
        for child in el.children() {
            if let Some(found) = visit(child, target) {
                return Some(found);
            }
        }
        None
    }
    for root in snap.roots() {
        if let Some(found) = visit(root, target) {
            return found;
        }
    }
    panic!("missing label `{target}`");
}

// ============================================================================
// Block 1: Tier-1S 0-LSB 整数物理像素滚动解耦 + ScrollTileRing
// ============================================================================

#[test]
fn stage4b2_tier1s_root_and_container_scroll_0_lsb_exact_with_scrollbar_and_tile_ring() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();

    let snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; display: flex; flex-direction: column; gap: 8px; padding: 8px; background: #ffffff">
                <view style="height: 72px; background: #e11d48; border-radius: 8px; padding: 8px">
                    <text style="color: #ffffff; font-size: 16px">"Row 0 - Alpha"</text>
                </view>
                <view style="height: 72px; background: #2563eb; border-radius: 8px; padding: 8px">
                    <text style="color: #ffffff; font-size: 16px">"Row 1 - Bravo"</text>
                </view>
                <view style="height: 72px; background: #16a34a; border-radius: 8px; padding: 8px">
                    <text style="color: #ffffff; font-size: 16px">"Row 2 - Charlie"</text>
                </view>
                <view style="height: 72px; background: #d97706; border-radius: 8px; padding: 8px">
                    <text style="color: #ffffff; font-size: 16px">"Row 3 - Delta"</text>
                </view>
                <view style="height: 72px; background: #7c3aed; border-radius: 8px; padding: 8px">
                    <text style="color: #ffffff; font-size: 16px">"Row 4 - Echo"</text>
                </view>
                <view style="height: 72px; background: #0f766e; border-radius: 8px; padding: 8px">
                    <text style="color: #ffffff; font-size: 16px">"Row 5 - Foxtrot"</text>
                </view>
            </view>
        }
    });

    // 1× 与 2× 整数 DPI 均应触发 `Tier-1S` 且相对全帧重建严格 0-LSB 逐比特相等。
    for &(scale, scroll_step) in &[(1.0_f32, 37_i32), (2.0_f32, 23_i32)] {
        let log_w = 320.0_f32;
        let log_h = 240.0_f32;
        let phys_w = (log_w * scale) as u32;
        let phys_h = (log_h * scale) as u32;
        let vp = Viewport::new(log_w, log_h, scale).expect("vp");

        let cfg = RenderTargetConfig::new(TextureFormat::Bgra8Unorm, phys_w as u16, phys_h as u16)
            .expect("cfg");
        let mut renderer = GpuRenderer::new(&ctx, cfg);
        let mut persistent = PersistentTarget::new();
        let mut paint = PaintCache::new();
        let mut scache = SceneCache::new();

        // 帧 0：初始全帧基线（含覆盖式垂直滚动条）。
        let env0 = SceneEnv::default();
        let scene0 =
            Scene::build_cached(&snap, vp, &env0, &InteractionPaths::default(), &mut scache)
                .expect("scene0");
        assert!(
            scene0.scrollbar().is_some(),
            "test scene must have a live overlay scrollbar"
        );
        let mut rec0 = dev.create_command_recorder(Some("tier1s f0"));
        let st0 = renderer
            .render_prepared_persistent_with_recorder(
                &scene0,
                &mut paint,
                &mut persistent,
                &mut rec0,
            )
            .expect("render f0");
        dev.submit(dev.finish_recorder(rec0)).expect("submit f0");
        paint.commit();
        persistent.commit_submitted(scene0.build_id(), !st0.partial_encode());
        assert!(!st0.scroll_blitted());

        // 帧 1：向下滚动 `scroll_step` 逻辑像素（整数物理位移）。
        let env1 = SceneEnv::default().with_scroll_offset(scroll_step);
        let scene1 =
            Scene::build_cached(&snap, vp, &env1, &InteractionPaths::default(), &mut scache)
                .expect("scene1");
        let mut rec1 = dev.create_command_recorder(Some("tier1s f1"));
        let st1 = renderer
            .render_prepared_persistent_with_recorder(
                &scene1,
                &mut paint,
                &mut persistent,
                &mut rec1,
            )
            .expect("render f1");
        dev.submit(dev.finish_recorder(rec1)).expect("submit f1");
        paint.commit();
        persistent.commit_submitted(scene1.build_id(), !st1.partial_encode());

        assert!(
            st1.scroll_blitted(),
            "scale={scale} integer scroll must activate Tier-1S scroll decoupling"
        );
        assert!(st1.partial_encode());
        assert!(
            st1.ops_encoded() < st0.ops_encoded(),
            "Tier-1S edge repaint ({}) must encode fewer ops than full frame ({})",
            st1.ops_encoded(),
            st0.ops_encoded()
        );
        // `FLIP_SEQUENTIAL` Present1 契约：搬移目标区必须完整汇报在 `last_encoded_physical_rects`。
        assert_eq!(
            persistent.last_encoded_physical_rects(),
            &[RectU32::new(0, 0, phys_w, phys_h)]
        );
        let ring_stats = renderer.scroll_tile_ring_stats();
        assert_eq!(ring_stats.blits_executed, 1);
        assert!(ring_stats.resident_tiles > 0);

        let actual = readback_persistent(
            &renderer,
            &persistent,
            phys_w,
            phys_h,
            TextureFormat::Bgra8Unorm,
        );
        let expected = render_fresh_full_frame(
            &mut renderer,
            &scene1,
            phys_w,
            phys_h,
            TextureFormat::Bgra8Unorm,
        );
        assert_eq!(
            max_byte_diff(&actual, &expected),
            0,
            "Tier-1S scroll (scale={scale}) must be 0-LSB bit-identical to full-frame render"
        );
    }

    // 元素级不透明纯色滚动容器（垂直 + 水平滚动）0-LSB 等价验证。
    let elem_snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; height: 240px; padding: 20px; background: #1e293b">
                <view
                    label="scroller"
                    style="width: 240px; height: 180px; overflow: auto; background: #f8fafc; padding: 8px; display: flex; flex-direction: column; gap: 10px"
                >
                    <view style="width: 400px; height: 60px; background: #ef4444">
                        <text style="font-size: 48px; color: #ffffff">"bbgg"</text>
                    </view>
                    <view style="width: 400px; height: 60px; background: #3b82f6" />
                    <view style="width: 400px; height: 60px; background: #22c55e" />
                    <view style="width: 400px; height: 60px; background: #eab308" />
                    <view style="width: 400px; height: 60px; background: #a855f7" />
                </view>
            </view>
        }
    });
    let scroller_id = find_node_by_label(&elem_snap, "scroller");
    let vp = Viewport::new(320.0, 240.0, 1.0).expect("vp");
    let cfg = RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 320, 240).expect("cfg");
    let mut renderer = GpuRenderer::new(&ctx, cfg);
    let mut persistent = PersistentTarget::new();
    let mut paint = PaintCache::new();
    let mut scache = SceneCache::new();

    let s0 = Scene::build_cached(
        &elem_snap,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut scache,
    )
    .expect("elem s0");
    let mut rec0 = dev.create_command_recorder(Some("elem f0"));
    let st0 = renderer
        .render_prepared_persistent_with_recorder(&s0, &mut paint, &mut persistent, &mut rec0)
        .expect("elem render0");
    dev.submit(dev.finish_recorder(rec0)).expect("submit elem0");
    paint.commit();
    persistent.commit_submitted(s0.build_id(), !st0.partial_encode());

    let env_scrolled =
        SceneEnv::default().with_scroll_offsets(vec![(scroller_id, ScrollOffset::new(56, 34))]);
    let s1 = Scene::build_cached(
        &elem_snap,
        vp,
        &env_scrolled,
        &InteractionPaths::default(),
        &mut scache,
    )
    .expect("elem s1");
    let mut rec1 = dev.create_command_recorder(Some("elem f1"));
    let st1 = renderer
        .render_prepared_persistent_with_recorder(&s1, &mut paint, &mut persistent, &mut rec1)
        .expect("elem render1");
    dev.submit(dev.finish_recorder(rec1)).expect("submit elem1");
    paint.commit();
    persistent.commit_submitted(s1.build_id(), !st1.partial_encode());

    assert!(
        st1.scroll_blitted(),
        "element scroll container must use Tier-1S"
    );
    // 容器位于 `(20, 20, 240, 180)`，Present1 脏区严格收敛至容器裁剪框。
    assert_eq!(
        persistent.last_encoded_physical_rects(),
        &[RectU32::new(20, 20, 240, 180)]
    );
    let actual = readback_persistent(&renderer, &persistent, 320, 240, TextureFormat::Bgra8Unorm);
    let expected = render_fresh_full_frame(&mut renderer, &s1, 320, 240, TextureFormat::Bgra8Unorm);
    assert_eq!(max_byte_diff(&actual, &expected), 0);

    drop(persistent);
    drop(renderer);
    assert_eq!(dev.live_resource_counts(), baseline);
}

#[test]
fn stage4b2_tier1s_rejects_fractional_dpi_fixed_translucent_rounded_backdrop_and_8bit_gradient() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();

    let plan_scroll = |snap: &PresentationSnapshot,
                       vp: Viewport,
                       phys: (u32, u32),
                       env1: SceneEnv,
                       fp16: bool| {
        let mut scache = SceneCache::new();
        let mut paint = PaintCache::new();
        let s0 = Scene::build_cached(
            snap,
            vp,
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut scache,
        )
        .expect("s0");
        paint.prepare(&s0);
        paint.commit();
        let s1 = Scene::build_cached(snap, vp, &env1, &InteractionPaths::default(), &mut scache)
            .expect("s1");
        paint.prepare(&s1);
        paint.plan_tier1s_scroll(phys, fp16)
    };
    let vp1 = Viewport::new(320.0, 200.0, 1.0).expect("vp");

    // 1. 1.25× DPI 下 1px 逻辑滚动 -> `NonIntegerPhysicalDelta`（保 0-LSB）。
    let tall = mount_snapshot(|| {
        view! {
            <view style="width: 320px; display: flex; flex-direction: column; gap: 8px; background: #ffffff">
                <view style="height: 160px; background: #ef4444" />
                <view style="height: 160px; background: #3b82f6" />
                <view style="height: 160px; background: #22c55e" />
            </view>
        }
    });
    assert_eq!(
        plan_scroll(
            &tall,
            Viewport::new(320.0, 200.0, 1.25).expect("vp"),
            (400, 250),
            SceneEnv::default().with_scroll_offset(1),
            false
        ),
        Err(ScrollDecoupleRejection::NonIntegerPhysicalDelta)
    );

    // 2. 存在 `position: fixed` 固定层覆盖滚动区 -> `HasFixedStickyOrNonScrollMutation`。
    let fixed_snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; display: flex; flex-direction: column; background: #ffffff">
                <view style="position: fixed; top: 10px; left: 10px; width: 80px; height: 40px; background: #111827" />
                <view style="height: 160px; background: #ef4444" />
                <view style="height: 160px; background: #3b82f6" />
                <view style="height: 160px; background: #22c55e" />
            </view>
        }
    });
    assert_eq!(
        plan_scroll(
            &fixed_snap,
            vp1,
            (320, 200),
            SceneEnv::default().with_scroll_offset(20),
            false
        ),
        Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation)
    );

    // 3. 半透明与圆角滚动容器 -> `NonOpaqueOrTransparentSurface`。
    for is_rounded in [false, true] {
        let snap = if is_rounded {
            mount_snapshot(|| {
                view! {
                    <view style="width: 320px; height: 200px; background: #0f172a">
                        <view label="c" style="width: 240px; height: 160px; overflow: auto; background: #ffffff; border-radius: 12px">
                            <view style="height: 360px; background: #3b82f6" />
                        </view>
                    </view>
                }
            })
        } else {
            mount_snapshot(|| {
                view! {
                    <view style="width: 320px; height: 200px; background: #0f172a">
                        <view label="c" style="width: 240px; height: 160px; overflow: auto; background: rgba(255, 255, 255, 0.7)">
                            <view style="height: 360px; background: #3b82f6" />
                        </view>
                    </view>
                }
            })
        };
        let cid = find_node_by_label(&snap, "c");
        assert_eq!(
            plan_scroll(
                &snap,
                vp1,
                (320, 200),
                SceneEnv::default().with_scroll_offsets(vec![(cid, ScrollOffset::new(0, 24))]),
                false
            ),
            Err(ScrollDecoupleRejection::NonOpaqueOrTransparentSurface)
        );
    }

    // 4. `backdrop-filter` 跨滚动区 -> `HasCrossBoundaryEffectOrBlend`。
    let bf_snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; display: flex; flex-direction: column; background: #ffffff">
                <view style="height: 160px; background: #ef4444" />
                <view style="height: 160px; background: rgba(255, 255, 255, 0.4); backdrop-filter: blur(8px)" />
                <view style="height: 160px; background: #22c55e" />
            </view>
        }
    });
    assert_eq!(
        plan_scroll(
            &bf_snap,
            vp1,
            (320, 200),
            SceneEnv::default().with_scroll_offset(16),
            false
        ),
        Err(ScrollDecoupleRejection::HasCrossBoundaryEffectOrBlend)
    );

    // 5. 屏幕空间线性渐变在 8-bit（IGN 抖动）与 FP16（绝对屏幕坐标 `dot(pos, grad) - s0`）均严拒以保 0-LSB。
    let grad_snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; display: flex; flex-direction: column; background: #ffffff">
                <view style="height: 200px; background: linear-gradient(180deg, #1d4ed8, #9333ea)" />
                <view style="height: 200px; background: #10b981" />
            </view>
        }
    });
    for fp16 in [false, true] {
        assert_eq!(
            plan_scroll(
                &grad_snap,
                vp1,
                (320, 200),
                SceneEnv::default().with_scroll_offset(20),
                fp16
            ),
            Err(ScrollDecoupleRejection::HasScreenSpaceDitheredGradient)
        );
    }

    // 6. 小数 `transform`、小数 `border-top`（1.1px）、非整数 DPI（1.1×）、椭圆模糊阴影与点线外轮廓均严拒以保 0-LSB。
    let frac_tx_snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; height: 240px; background: #0f172a; padding-top: 8px">
                <view label="sc" style="width: 320px; height: 200px; overflow: auto; background: #ffffff">
                    <view style="height: 60px; margin-top: 120px; transform: translateY(0.1px); transform-origin: 0 0; background: #000000" />
                    <view style="height: 100px; background: #e2e8f0" />
                </view>
            </view>
        }
    });
    let frac_cid = find_node_by_label(&frac_tx_snap, "sc");
    assert_eq!(
        plan_scroll(
            &frac_tx_snap,
            Viewport::new(320.0, 240.0, 1.0).expect("vp"),
            (320, 240),
            SceneEnv::default().with_scroll_offsets(vec![(frac_cid, ScrollOffset::new(0, 37))]),
            false
        ),
        Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation)
    );
    let tier0_reject_snaps = [
        mount_snapshot(|| {
            view! {
                <view style="width: 320px; background: #ffffff">
                    <view style="height: 150px; background: #ffffff" />
                    <view style="height: 60px; background: #ffffff; border-top: 1.1px solid #000000" />
                    <view style="height: 200px; background: #ffffff" />
                </view>
            }
        }),
        mount_snapshot(|| {
            view! {
                <view style="width: 320px; background: #ffffff">
                    <view style="height: 60px; margin-top: 60px; border-radius: 16px / 8px; box-shadow: 0px 0px 16px rgba(0, 0, 0, 0.8); background: #ffffff" />
                    <view style="height: 300px; background: #ffffff" />
                </view>
            }
        }),
        mount_snapshot(|| {
            view! {
                <view style="width: 320px; background: #ffffff">
                    <view style="height: 60px; margin-top: 60px; outline: 1px dotted #000000; background: #ffffff" />
                    <view style="height: 300px; background: #ffffff" />
                </view>
            }
        }),
        mount_snapshot(|| {
            view! {
                <view style="width: 320px; background: #000000">
                    <view style="height: 160px; background: #000000" />
                    <view style="width: 200px; height: 200px; overflow: hidden; border-radius: 59px; visibility: hidden">
                        <view style="width: 200px; height: 200px; border-radius: 58px; background: #ffffff; visibility: visible" />
                    </view>
                    <view style="height: 200px; background: #000000" />
                </view>
            }
        }),
    ];
    for snap_case in &tier0_reject_snaps {
        assert_eq!(
            plan_scroll(
                snap_case,
                Viewport::new(320.0, 240.0, 1.0).expect("vp"),
                (320, 240),
                SceneEnv::default().with_scroll_offset(37),
                false
            ),
            Err(ScrollDecoupleRejection::HasFixedStickyOrNonScrollMutation)
        );
    }
    assert_eq!(
        plan_scroll(
            &tall,
            Viewport::new(300.0, 200.0, 1.1).expect("vp"),
            (330, 220),
            SceneEnv::default().with_scroll_offset(140),
            false
        ),
        Err(ScrollDecoupleRejection::NonIntegerPhysicalDelta)
    );

    // 7. 缩放容器拒收；纯整数平移容器使用世界空间 `padding_box`。
    let scale_sc_snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; height: 200px; background: #0f172a">
                <view label="sc" style="width: 240px; height: 160px; overflow: auto; background: #ffffff; transform: scale(0.5, 1.0)">
                    <view style="height: 360px; background: #3b82f6" />
                </view>
            </view>
        }
    });
    let scale_cid = find_node_by_label(&scale_sc_snap, "sc");
    assert_eq!(
        plan_scroll(
            &scale_sc_snap,
            vp1,
            (320, 200),
            SceneEnv::default().with_scroll_offsets(vec![(scale_cid, ScrollOffset::new(0, 20))]),
            false
        ),
        Err(ScrollDecoupleRejection::UnsupportedContainerClipOrTransform)
    );
    let translated_sc_snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; height: 200px; background: #0f172a; display: flex">
                <view style="width: 20px; height: 180px; background: #ef4444" />
                <view label="sc" style="width: 200px; height: 160px; overflow: auto; background: #ffffff; transform: translate(20px, 10px)">
                    <view style="height: 120px; background: #3b82f6" />
                    <view style="height: 120px; background: #22c55e" />
                    <view style="height: 120px; background: #f59e0b" />
                </view>
            </view>
        }
    });
    let tx_cid = find_node_by_label(&translated_sc_snap, "sc");
    let tx_op = plan_scroll(
        &translated_sc_snap,
        vp1,
        (320, 200),
        SceneEnv::default().with_scroll_offsets(vec![(tx_cid, ScrollOffset::new(0, 20))]),
        false,
    )
    .expect("integer-translated opaque container uses world padding_box");
    assert_eq!(tx_op.full_clip_phys.x, 40);
    assert_eq!(tx_op.full_clip_phys.y, 10);

    // 8. `background-clip: content-box` 与负偏移 `outline` 容器 -> `NonOpaqueOrTransparentSurface`。
    for is_outline in [false, true] {
        let snap = if is_outline {
            mount_snapshot(|| {
                view! {
                    <view style="width: 320px; height: 200px; background: #0f172a">
                        <view label="c" style="width: 240px; height: 160px; overflow: auto; background: #ffffff; outline: 4px solid #ef4444; outline-offset: -8px">
                            <view style="height: 360px; background: #3b82f6" />
                        </view>
                    </view>
                }
            })
        } else {
            mount_snapshot(|| {
                view! {
                    <view style="width: 320px; height: 200px; background: #0f172a">
                        <view label="c" style="width: 240px; height: 160px; overflow: auto; padding: 16px; background: #ffffff; background-clip: content-box">
                            <view style="height: 360px; background: #3b82f6" />
                        </view>
                    </view>
                }
            })
        };
        let cid = find_node_by_label(&snap, "c");
        assert_eq!(
            plan_scroll(
                &snap,
                vp1,
                (320, 200),
                SceneEnv::default().with_scroll_offsets(vec![(cid, ScrollOffset::new(0, 20))]),
                false
            ),
            Err(ScrollDecoupleRejection::NonOpaqueOrTransparentSurface)
        );
    }

    assert_eq!(dev.live_resource_counts(), baseline);
}

// ============================================================================
// Block 2: NativeVisualPlan 单一权威、时钟锚定求值器与离屏读回不变量
// ============================================================================

#[test]
fn stage4b2_native_visual_plan_unifies_spin_and_hdr_slices_and_preserves_readback_pixels() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();

    let snap = mount_snapshot(|| {
        view! {
            <view style="width: 320px; height: 180px; background: #0f172a; padding: 16px; display: flex; gap: 24px; align-items: center">
                <view label="spin_wrap" style="width: 48px; height: 48px; display: flex; align-items: center; justify-content: center">
                    <icon glyph={zenui_icons_lucide::LOADER_2} class="size-8 animate-spin" style="color: #38bdf8" />
                </view>
                <view label="hdr_leaf" style="width: 120px; height: 96px; background: #f43f5e" />
            </view>
        }
    });
    let hdr_node = find_node_by_label(&snap, "hdr_leaf");
    let vp = Viewport::new(320.0, 180.0, 1.0).expect("vp");
    let mut cache = SceneCache::new();
    let scene = Scene::build_cached_with_delta(
        &snap,
        None,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let candidates = [HdrOverlayCandidate {
        node_id: hdr_node,
        surface_tag: 0x4844_5231,
        is_hdr_content: true,
    }];
    let plan = scene.build_native_visual_plan(&candidates, false);
    assert!(
        plan.visuals
            .iter()
            .any(|v| matches!(v.role, NativeVisualRole::HdrOverlay { .. })),
        "NativeVisualPlan must include the eligible HdrOverlay visual"
    );
    let spin_entry = plan
        .visuals
        .iter()
        .find(|v| matches!(v.role, NativeVisualRole::SpinAnimation { .. }))
        .expect("NativeVisualPlan must also include the eligible SpinAnimation visual");
    let eval_clock = NativeVisualClockEpoch {
        time_frequency: 10_000_000,
        current_time: 10_000_000,
        next_estimated_frame_time: 10_100_000,
    };
    let spin_tf = plan
        .evaluate_visual_transform(spin_entry.visual_id, eval_clock, 12_600_000)
        .expect("spin visual transform evaluated");
    match spin_entry.animation {
        Some(CompositorAnimation::LinearInfiniteRotate {
            start_deg,
            deg_per_sec,
            period_sec,
        }) => {
            let (_, expected_deg) = evaluate_spin_angle_at_clock(
                start_deg,
                deg_per_sec,
                period_sec,
                eval_clock,
                12_600_000,
            );
            assert!((spin_tf.rotation_deg - expected_deg).abs() < 1e-4);
        }
        other => panic!("expected LinearInfiniteRotate animation, got {other:?}"),
    }
    // 校验 `slices` 严格连续覆盖且不重叠，并确认所有离载视觉下标均落在覆盖范围内。
    let mut expected_cursor = 0usize;
    for slice in &plan.slices {
        match slice {
            VisualSlice::MainTarget { item_range } => {
                assert_eq!(item_range.start, expected_cursor);
                expected_cursor = item_range.end;
            }
            VisualSlice::HdrOverlay { item_index, .. } => {
                assert_eq!(*item_index as usize, expected_cursor);
                expected_cursor += 1;
            }
        }
    }
    assert!(expected_cursor >= scene.elements().len());
    let live_omitted = plan.omitted_items_for_mode(false);
    let readback_omitted = plan.omitted_items_for_mode(true);
    assert!(
        live_omitted
            .iter()
            .all(|&idx| (idx as usize) < expected_cursor)
    );
    assert!(!live_omitted.is_empty());
    assert!(readback_omitted.is_empty());

    // 锚定 `DCOMPOSITION_FRAME_STATISTICS` 的确定性时钟求值器校验。
    let clock = NativeVisualClockEpoch {
        time_frequency: 10_000_000,
        current_time: 50_000_000,
        next_estimated_frame_time: 50_166_667,
    };
    let (anchor_deg, eval_deg) = evaluate_spin_angle_at_clock(
        45.0,
        360.0,
        1.0,
        clock,
        clock.next_estimated_frame_time + 2_500_000,
    );
    assert!((eval_deg - (anchor_deg + 90.0)).abs() < 1e-3);
    for entry in &plan.visuals {
        let tf = plan
            .evaluate_visual_transform(
                entry.visual_id,
                clock,
                clock.next_estimated_frame_time + 2_500_000,
            )
            .expect("visual transform");
        assert!(tf.matrix.iter().all(|v| v.is_finite()));
    }

    // GPU 验证：离屏读回 (`omitted = &[]`) 必须完整绘出 `hdr_leaf` 红色像素，而实时省略主目标跳过它。
    let cfg = RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 320, 180).expect("cfg");
    let mut renderer = GpuRenderer::new(&ctx, cfg);
    let tex_rb = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4b2 readback"),
            320,
            180,
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("tex_rb");
    let view_rb = dev
        .create_texture_view(tex_rb, &TextureViewDescriptor::default())
        .expect("view_rb");
    let tex_live = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4b2 live"),
            320,
            180,
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("tex_live");
    let view_live = dev
        .create_texture_view(tex_live, &TextureViewDescriptor::default())
        .expect("view_live");

    let mut paint_rb = PaintCache::new();
    let mut rec_rb = dev.create_command_recorder(Some("readback pass"));
    renderer
        .render_prepared_with_omissions_recorder(
            &scene,
            &mut paint_rb,
            readback_omitted,
            view_rb,
            &mut rec_rb,
        )
        .expect("render rb");
    dev.submit(dev.finish_recorder(rec_rb)).expect("submit rb");

    let mut paint_live = PaintCache::new();
    let mut rec_live = dev.create_command_recorder(Some("live pass"));
    renderer
        .render_prepared_with_omissions_recorder(
            &scene,
            &mut paint_live,
            live_omitted,
            view_live,
            &mut rec_live,
        )
        .expect("render live");
    dev.submit(dev.finish_recorder(rec_live))
        .expect("submit live");

    let rb_pixels = dev
        .readback_texture(tex_rb, Extent3d::d2(320, 180), TextureFormat::Bgra8Unorm)
        .expect("rb read");
    let live_pixels = dev
        .readback_texture(tex_live, Extent3d::d2(320, 180), TextureFormat::Bgra8Unorm)
        .expect("live read");

    // `hdr_leaf` 位于 x ≈ [88..208], y ≈ [42..138]，中心 (140, 90)。
    let p_rb = rb_pixels.pixel_4(140, 90).expect("p_rb");
    let p_live = live_pixels.pixel_4(140, 90).expect("p_live");
    // BGRA: `#f43f5e` -> B=0x5e(94), G=0x3f(63), R=0xf4(244)
    assert_eq!(
        p_rb,
        [0x5e, 0x3f, 0xf4, 255],
        "readback must render hdr_leaf"
    );
    // BGRA: `#0f172a` -> B=0x2a(42), G=0x17(23), R=0x0f(15)
    assert_eq!(
        p_live,
        [0x2a, 0x17, 0x0f, 255],
        "live main target must omit hdr_leaf"
    );

    dev.destroy_texture_view(view_rb);
    dev.destroy_texture(tex_rb);
    dev.destroy_texture_view(view_live);
    dev.destroy_texture(tex_live);
    drop(renderer);
    assert_eq!(dev.live_resource_counts(), baseline);
}

// ============================================================================
// Block 3: SurfaceLease 零拷贝 <canvas> / 3D / 视频端到端集成
// ============================================================================

#[test]
fn stage4b2_surface_lease_zero_copy_alpha_orientation_crop_rounded_fp16_and_validation() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();

    // 1. 构造 16×16 外部源纹理：外圈 4px 纯白高不透明哨兵 `(255,255,255,255)`，内圈 8×8 (`source_crop = (4,4,8,8)`)
    //    分四象限着色：TL=红(255,0,0,128)、TR=绿(0,255,0,128)、BL=蓝(0,0,255,128)、BR=黄(255,255,0,128)（Straight）。
    let mut src_rgba = vec![0_u8; 16 * 16 * 4];
    for y in 0..16_usize {
        for x in 0..16_usize {
            let idx = (y * 16 + x) * 4;
            let px = if !(4..12).contains(&x) || !(4..12).contains(&y) {
                [255, 255, 255, 255]
            } else {
                let right = x >= 8;
                let bottom = y >= 8;
                match (right, bottom) {
                    (false, false) => [255, 0, 0, 128],
                    (true, false) => [0, 255, 0, 128],
                    (false, true) => [0, 0, 255, 128],
                    (true, true) => [255, 255, 0, 128],
                }
            };
            src_rgba[idx..idx + 4].copy_from_slice(&px);
        }
    }
    let mk_tv = |label, w, h, fmt, usage| {
        let t = dev
            .create_texture(&TextureDescriptor::d2(Some(label), w, h, fmt, usage))
            .expect(label);
        let v = dev
            .create_texture_view(t, &TextureViewDescriptor::default())
            .expect(label);
        (t, v)
    };
    let (ext_tex, ext_view) = mk_tv(
        "stage4b2 ext canvas",
        16,
        16,
        TextureFormat::Rgba8Unorm,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    upload_tex(&dev, ext_tex, &src_rgba, 16 * 4, 16, 16);

    // 同步推进一次围栏以验证 `ExternalSyncKind::SharedFence`。
    assert!(dev.signal_and_wait_fence(2_000).expect("fence"));

    let cfg = RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 128, 128).expect("cfg");
    let mut renderer = GpuRenderer::new(&ctx, cfg);

    let (dst_tex, dst_view) = mk_tv(
        "stage4b2 ext dst",
        128,
        128,
        TextureFormat::Bgra8Unorm,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
    );

    // 测试 Straight / BottomLeft / source_crop 零洋红渗色 + 圆角裁剪 + SharedFence。
    let desc_straight = ExternalTextureDesc {
        width: 16,
        height: 16,
        format: TextureFormat::Rgba8Unorm,
        color_space: ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Straight,
        source_crop: Some(RectU32::new(4, 4, 8, 8)),
        orientation: ExternalOrientation::BottomLeft,
        sync: ExternalSyncKind::SharedFence { value: 1 },
    };
    let mut lease = renderer
        .register_external_surface_lease(ext_view, desc_straight, 1, 1)
        .expect("register lease");
    assert!(!lease.is_transient_aliasable());

    let mut rec = dev.create_command_recorder(Some("ext surface draw"));
    rec.begin_render_pass(&zenui_render::zenui_gpu::RenderPassDescriptor {
        label: Some("clear dst"),
        color_attachments: &[zenui_render::zenui_gpu::ColorAttachment {
            view: dst_view,
            load_op: zenui_render::zenui_gpu::LoadOp::Clear(ClearColor::BLACK),
            store_op: zenui_render::zenui_gpu::StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.end_render_pass();

    let draw = ExternalSurfaceDraw {
        lease,
        dst_rect: zenui_render::Rect::new(16.0, 16.0, 64.0, 64.0),
        clip_rect: zenui_render::Rect::new(0.0, 0.0, 128.0, 128.0),
        corner_radii: [16.0; 4],
        opacity: 1.0,
        linear_filter: true,
    };
    renderer
        .encode_external_surface(&mut rec, dst_view, (128, 128), &draw)
        .expect("encode ext");
    dev.submit(dev.finish_recorder(rec)).expect("submit ext");
    renderer.clear_post_ephemeral_bgs();

    let rb = dev
        .readback_texture(dst_tex, Extent3d::d2(128, 128), TextureFormat::Bgra8Unorm)
        .expect("rb ext");
    // 圆角外角 (17, 17) 位于 16px 圆角外侧，必须保持黑色底色！
    assert_eq!(rb.pixel_4(17, 17).unwrap(), [0, 0, 0, 255]);
    // `BottomLeft` 上下翻转：目标左上象限采样源左下象限（蓝 `[0, 0, 255, 128]` Straight 预乘 -> B≈128, G=0, R=0）。
    let tl = rb.pixel_4(32, 32).unwrap();
    assert!(
        tl[0] >= 120 && tl[0] <= 136 && tl[1] == 0 && tl[2] == 0,
        "tl={tl:?}"
    );
    // 目标右下象限采样源右上象限（绿 `[0, 255, 0, 128]` Straight -> B=0, G≈128, R=0）。
    let br = rb.pixel_4(64, 64).unwrap();
    assert!(
        br[1] >= 120 && br[1] <= 136 && br[0] == 0 && br[2] == 0,
        "br={br:?}"
    );
    // `source_crop` 四边紧贴外圈纯白(255,255,255,255)哨兵：任意外圈渗色均会使通道 > 136 或使纯色象限冒出杂色。
    for &(x, y) in &[(32, 16), (16, 32)] {
        let p = rb.pixel_4(x, y).unwrap();
        assert!(
            p[0] <= 136 && p[1] == 0 && p[2] == 0,
            "top/left source_crop bleed at ({x},{y}): {p:?}"
        );
    }
    for &(x, y) in &[(64, 79), (79, 64)] {
        let p = rb.pixel_4(x, y).unwrap();
        assert!(
            p[1] <= 136 && p[0] == 0 && p[2] == 0,
            "bottom/right source_crop bleed at ({x},{y}): {p:?}"
        );
    }

    // 负向契约：使用与渲染器同格式（`Bgra8Unorm`）的目标校验真实自别名、失活、纪元、LUID 与 `PqBt2020` 拒收。
    let mut rec_err = dev.create_command_recorder(Some("ext err"));
    let (alias_tex, alias_view) = mk_tv(
        "stage4b2 self alias",
        4,
        4,
        TextureFormat::Bgra8Unorm,
        TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
    );
    let alias_desc = ExternalTextureDesc {
        width: 4,
        height: 4,
        format: TextureFormat::Bgra8Unorm,
        color_space: ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Opaque,
        source_crop: None,
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SameQueue,
    };
    let alias_lease = renderer
        .register_external_surface_lease(alias_view, alias_desc, 1, 1)
        .expect("alias lease");
    let alias_err = renderer
        .encode_external_surface(
            &mut rec_err,
            alias_view,
            (4, 4),
            &ExternalSurfaceDraw {
                lease: alias_lease,
                ..draw
            },
        )
        .expect_err("self-aliasing external view must be rejected");
    assert!(
        alias_err
            .to_string()
            .contains("cannot alias its own render target view"),
        "unexpected self-alias error: {alias_err}"
    );
    let comp_alias_err = renderer
        .composite_external_surface_lease(
            &alias_lease,
            [0.0, 0.0, 4.0, 4.0],
            [0.0; 4],
            1.0,
            false,
            alias_view,
            None,
        )
        .expect_err("composite_external_surface_lease must reject self-aliasing view");
    assert!(
        comp_alias_err
            .to_string()
            .contains("cannot alias its own render target view"),
        "unexpected composite self-alias error: {comp_alias_err}"
    );
    renderer.unregister_external_surface_lease(alias_lease.handle());
    dev.destroy_texture_view(alias_view);
    dev.destroy_texture(alias_tex);

    lease.invalidate();
    let check_encode_err =
        |r: &mut GpuRenderer, rec_e: &mut _, bad_lease: SurfaceLease, needle: &str| {
            let err = r
                .encode_external_surface(
                    rec_e,
                    dst_view,
                    (128, 128),
                    &ExternalSurfaceDraw {
                        lease: bad_lease,
                        ..draw
                    },
                )
                .expect_err(needle);
            assert!(
                err.to_string().contains(needle),
                "expected `{needle}`, got: {err}"
            );
        };
    let check_comp_err = |r: &mut GpuRenderer, bad_lease: &SurfaceLease, needle: &str| {
        let err = r
            .composite_external_surface_lease(
                bad_lease,
                [0.0, 0.0, 64.0, 64.0],
                [0.0; 4],
                1.0,
                false,
                dst_view,
                None,
            )
            .expect_err(needle);
        assert!(
            err.to_string().contains(needle),
            "expected `{needle}`, got: {err}"
        );
    };
    check_encode_err(&mut renderer, &mut rec_err, lease, "invalidated");
    let wrong_epoch_handle = ExternalTextureHandle::new(
        draw.lease.handle().id(),
        draw.lease.handle().generation(),
        DeviceEpoch::new(dev.epoch().get().wrapping_add(99)).unwrap(),
    )
    .unwrap();
    let wrong_epoch_lease =
        SurfaceLease::new(wrong_epoch_handle, 1, 1, dev.adapter_luid(), desc_straight);
    check_encode_err(&mut renderer, &mut rec_err, wrong_epoch_lease, "epoch");
    if let Some(luid) = dev.adapter_luid() {
        let wrong_luid = SurfaceLease::new(
            draw.lease.handle(),
            1,
            1,
            Some(luid ^ 0x1234),
            desc_straight,
        );
        check_encode_err(&mut renderer, &mut rec_err, wrong_luid, "adapter LUID");
        check_comp_err(&mut renderer, &wrong_luid, "adapter LUID");
        let missing_luid = SurfaceLease::new(draw.lease.handle(), 1, 1, None, desc_straight);
        check_encode_err(&mut renderer, &mut rec_err, missing_luid, "adapter LUID");
        check_comp_err(&mut renderer, &missing_luid, "adapter LUID");
    }
    // `ColorSpace::PqBt2020` 在格式完全匹配的真视图上必须按 `PqBt2020` 显式拒收，绝不被格式不匹配掩盖。
    let (pq10_tex, pq10_view) = mk_tv(
        "stage4b2 pq10",
        4,
        4,
        TextureFormat::Rgb10a2Unorm,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    let pq10_desc = ExternalTextureDesc {
        format: TextureFormat::Rgb10a2Unorm,
        color_space: ColorSpace::PqBt2020,
        ..alias_desc
    };
    let pq_reg_err = renderer
        .register_external_surface_lease(pq10_view, pq10_desc, 1, 1)
        .expect_err("ColorSpace::PqBt2020 register must fail");
    assert!(
        pq_reg_err.to_string().contains("PqBt2020"),
        "unexpected PQ register error: {pq_reg_err}"
    );
    dev.destroy_texture_view(pq10_view);
    dev.destroy_texture(pq10_tex);
    let pq_same_fmt = SurfaceLease::new(
        draw.lease.handle(),
        1,
        1,
        dev.adapter_luid(),
        ExternalTextureDesc {
            color_space: ColorSpace::PqBt2020,
            ..desc_straight
        },
    );
    check_encode_err(&mut renderer, &mut rec_err, pq_same_fmt, "PqBt2020");
    check_comp_err(&mut renderer, &pq_same_fmt, "PqBt2020");
    renderer.unregister_external_surface_lease(draw.lease.handle());
    check_encode_err(&mut renderer, &mut rec_err, draw.lease, "no longer valid");
    // 底层视图被销毁后继续编码必须干净返回 `Err`（不 panic、不绑定过期视图）。
    let (stale_tex, stale_view) = mk_tv(
        "stage4b2 stale ext",
        4,
        4,
        TextureFormat::Rgba8Unorm,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    let stale_desc = ExternalTextureDesc {
        format: TextureFormat::Rgba8Unorm,
        ..alias_desc
    };
    let stale_lease = renderer
        .register_external_surface_lease(stale_view, stale_desc, 1, 1)
        .expect("stale lease");
    dev.destroy_texture_view(stale_view);
    check_encode_err(&mut renderer, &mut rec_err, stale_lease, "no longer valid");
    renderer.unregister_external_surface_lease(stale_lease.handle());
    dev.destroy_texture(stale_tex);
    drop(dev.finish_recorder(rec_err));

    // FP16 线性外部 HDR 纹理（`1.5, 0.5, 0.25, 1.0`）直通写入 `Rgba16Float` 目标保留 > 1.0 高光，
    // 并在 8-bit `Bgra8Unorm` 目标下执行精确 linear -> sRGB 编码（不再暗化为 55/255）。
    let mut hdr_bytes = Vec::with_capacity(8 * 8 * 8);
    for _ in 0..64 {
        hdr_bytes.extend_from_slice(&pack_rgba16f([1.5, 0.5, 0.25, 1.0]));
    }
    let (ext_fp16_tex, ext_fp16_view) = mk_tv(
        "stage4b2 ext fp16",
        8,
        8,
        TextureFormat::Rgba16Float,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    upload_tex(&dev, ext_fp16_tex, &hdr_bytes, 8 * 8, 8, 8);

    // 先在 8-bit `Bgra8Unorm` 目标绘制 `Rgba16Float`（线性 0.25 应编码为 sRGB ~137/255），
    // 再切换至 `Rgba16Float` 目标复用同一活跃租约（验证 format-changing resize 保留活跃租约）。
    let fp16_desc = ExternalTextureDesc {
        width: 8,
        height: 8,
        format: TextureFormat::Rgba16Float,
        color_space: ColorSpace::LinearScRgb,
        alpha_mode: ExternalAlphaMode::Opaque,
        source_crop: None,
        orientation: ExternalOrientation::Rotate90,
        sync: ExternalSyncKind::SameQueue,
    };
    let fp16_lease = renderer
        .register_external_surface_lease(ext_fp16_view, fp16_desc, 2, 1)
        .expect("fp16 lease");
    let mut rec_lin_to_sdr = dev.create_command_recorder(Some("lin to sdr"));
    renderer
        .encode_external_surface(
            &mut rec_lin_to_sdr,
            dst_view,
            (128, 128),
            &ExternalSurfaceDraw {
                lease: fp16_lease,
                dst_rect: zenui_render::Rect::new(0.0, 0.0, 32.0, 32.0),
                clip_rect: zenui_render::Rect::new(0.0, 0.0, 128.0, 128.0),
                corner_radii: [0.0; 4],
                opacity: 1.0,
                linear_filter: false,
            },
        )
        .expect("linear ext -> sdr target");
    dev.submit(dev.finish_recorder(rec_lin_to_sdr))
        .expect("submit lin to sdr");
    renderer.clear_post_ephemeral_bgs();
    let rb_sdr = dev
        .readback_texture(dst_tex, Extent3d::d2(128, 128), TextureFormat::Bgra8Unorm)
        .expect("rb lin to sdr");
    let p_sdr = rb_sdr.pixel_4(16, 16).unwrap();
    // Bgra8Unorm: [B, G, R, A]；线性 [1.5, 0.5, 0.25] -> sRGB ~[255, 188, 137]。
    assert!(
        p_sdr[2] == 255 && (p_sdr[1] as i32 - 188).abs() <= 2 && (p_sdr[0] as i32 - 137).abs() <= 2,
        "linear->sRGB encode mismatch on 8-bit target: {p_sdr:?}"
    );

    // 硬件 sRGB 外部纹理 (`Bgra8UnormSrgb` byte 188 ≈ linear 0.50) 写入 `Rgba16Float` 目标不得二次伽马解码。
    let (srgb_ext_tex, srgb_ext_view) = mk_tv(
        "stage4b2 ext bgra srgb",
        8,
        8,
        TextureFormat::Bgra8UnormSrgb,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    let srgb_pixels: Vec<u8> = [188_u8, 188, 188, 255].repeat(64);
    upload_tex(&dev, srgb_ext_tex, &srgb_pixels, 8 * 4, 8, 8);

    let (dst_fp16_tex, dst_fp16_view) = mk_tv(
        "stage4b2 dst fp16",
        32,
        32,
        TextureFormat::Rgba16Float,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
    );

    renderer.resize(RenderTargetConfig::new(TextureFormat::Rgba16Float, 32, 32).expect("fp16 cfg"));
    let srgb_lease = renderer
        .register_external_surface_lease(
            srgb_ext_view,
            ExternalTextureDesc {
                width: 8,
                height: 8,
                format: TextureFormat::Bgra8UnormSrgb,
                color_space: ColorSpace::LegacySrgb8,
                alpha_mode: ExternalAlphaMode::Premultiplied,
                source_crop: None,
                orientation: ExternalOrientation::TopLeft,
                sync: ExternalSyncKind::SameQueue,
            },
            3,
            1,
        )
        .expect("srgb lease");
    let mut rec_fp16 = dev.create_command_recorder(Some("fp16 ext"));
    rec_fp16.begin_render_pass(&zenui_render::zenui_gpu::RenderPassDescriptor {
        label: Some("clear fp16"),
        color_attachments: &[zenui_render::zenui_gpu::ColorAttachment {
            view: dst_fp16_view,
            load_op: zenui_render::zenui_gpu::LoadOp::Clear(ClearColor::BLACK),
            store_op: zenui_render::zenui_gpu::StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec_fp16.end_render_pass();
    renderer
        .encode_external_surface(
            &mut rec_fp16,
            dst_fp16_view,
            (32, 32),
            &ExternalSurfaceDraw {
                lease: fp16_lease,
                dst_rect: zenui_render::Rect::new(0.0, 0.0, 16.0, 32.0),
                clip_rect: zenui_render::Rect::new(0.0, 0.0, 32.0, 32.0),
                corner_radii: [0.0; 4],
                opacity: 1.0,
                linear_filter: false,
            },
        )
        .expect("encode fp16 ext after format resize");
    renderer
        .encode_external_surface(
            &mut rec_fp16,
            dst_fp16_view,
            (32, 32),
            &ExternalSurfaceDraw {
                lease: srgb_lease,
                dst_rect: zenui_render::Rect::new(16.0, 0.0, 16.0, 32.0),
                clip_rect: zenui_render::Rect::new(0.0, 0.0, 32.0, 32.0),
                corner_radii: [0.0; 4],
                opacity: 1.0,
                linear_filter: false,
            },
        )
        .expect("encode srgb ext to fp16");
    dev.submit(dev.finish_recorder(rec_fp16))
        .expect("submit fp16");
    renderer.clear_post_ephemeral_bgs();

    let rb_fp16 = dev
        .readback_texture(
            dst_fp16_tex,
            Extent3d::d2(32, 32),
            TextureFormat::Rgba16Float,
        )
        .expect("rb fp16");
    let off = 16 * (rb_fp16.bytes_per_row as usize) + 8 * 8;
    let px = unpack_rgba16f(&rb_fp16.bytes[off..off + 8]);
    assert!(
        (px[0] - 1.5).abs() < 0.02 && (px[1] - 0.5).abs() < 0.02 && (px[2] - 0.25).abs() < 0.02,
        "FP16 HDR passthrough mismatch: {px:?}"
    );
    let off_srgb = 16 * (rb_fp16.bytes_per_row as usize) + 24 * 8;
    let px_srgb = unpack_rgba16f(&rb_fp16.bytes[off_srgb..off_srgb + 8]);
    assert!(
        (px_srgb[0] - 0.503).abs() < 0.02 && (px_srgb[1] - 0.503).abs() < 0.02,
        "Bgra8UnormSrgb on FP16 target must not double-decode gamma: {px_srgb:?}"
    );

    renderer.unregister_external_surface_lease(srgb_lease.handle());
    renderer.unregister_external_surface_lease(fp16_lease.handle());
    dev.destroy_texture_view(srgb_ext_view);
    dev.destroy_texture(srgb_ext_tex);
    dev.destroy_texture_view(dst_fp16_view);
    dev.destroy_texture(dst_fp16_tex);
    dev.destroy_texture_view(ext_fp16_view);
    dev.destroy_texture(ext_fp16_tex);
    dev.destroy_texture_view(dst_view);
    dev.destroy_texture(dst_tex);
    dev.destroy_texture_view(ext_view);
    dev.destroy_texture(ext_tex);
    drop(renderer);
    assert_eq!(dev.live_resource_counts(), baseline);
}

// ============================================================================
// Block 4: 条件根级纯深度整数内切核 Early-Z 0-LSB 逐像素等价与门禁验证
// ============================================================================

#[test]
fn stage4b2_conditional_early_z_0_lsb_parity_convex_concave_and_gating() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device().clone();
    let baseline = dev.live_resource_counts();

    // 1. 高过绘堆叠场景：5 张重叠不透明凸圆角/squircle/bevel 卡片 + 外阴影 + 文本 + 中间半透明遮罩层。
    let high_overdraw = mount_snapshot(|| {
        view! {
            <view style="position: relative; width: 320px; height: 240px; background: #0f172a">
                <view style="position: absolute; top: 8px; left: 8px; width: 304px; height: 224px; background: #dc2626; border-radius: 16px; border: 3px solid #fef08a; box-shadow: 0px 4px 12px rgba(0, 0, 0, 0.5)">
                    <text style="color: #ffffff; font-size: 16px">"Layer 0 background text"</text>
                </view>
                <view style="position: absolute; top: 18px; left: 18px; width: 284px; height: 204px; background: #2563eb; border-radius: 20px; corner-shape: squircle; border: 2px solid #93c5fd">
                    <text style="color: #ffffff; font-size: 16px">"Layer 1 squircle card"</text>
                </view>
                <view style="position: absolute; top: 28px; left: 28px; width: 264px; height: 184px; background: rgba(16, 185, 129, 0.55); border-radius: 14px" />
                <view style="position: absolute; top: 38px; left: 38px; width: 244px; height: 164px; background: #7c3aed; border-radius: 18px; corner-shape: bevel; border: 2px solid #ddd6fe">
                    <text style="color: #ffffff; font-size: 16px">"Layer 3 bevel foreground"</text>
                </view>
                <view style="position: absolute; top: 96px; left: 72px; width: 176px; height: 48px; background: rgba(255, 255, 255, 0.85); border-radius: 10px; padding: 8px">
                    <text style="color: #111827; font-size: 14px">"Top Translucent Badge"</text>
                </view>
            </view>
        }
    });

    let vp = Viewport::new(320.0, 240.0, 1.0).expect("vp");
    let scene = Scene::build(&high_overdraw, vp).expect("high overdraw scene");
    let cfg = RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 320, 240).expect("cfg");
    let mut renderer = GpuRenderer::new(&ctx, cfg);

    // 冷启动首帧直接命中 Early-Z + 模糊阴影（未先跑 Disabled 预热），验证 Spandrel LUT
    // 布局与 3D 纹理在 Early-Z Pass 2 管线编译前即已就绪，零 panic 且 0-LSB 对等。
    let mut cold_ez_renderer = GpuRenderer::new(&ctx, cfg);
    cold_ez_renderer.set_early_z_policy(EarlyZPolicy::Auto);
    let pixels_cold_ez = render_fresh_full_frame(
        &mut cold_ez_renderer,
        &scene,
        320,
        240,
        TextureFormat::Bgra8Unorm,
    );
    assert!(
        cold_ez_renderer.last_early_z_stats().active,
        "fresh cold renderer must activate Early-Z on frame 1 with blur shadow"
    );
    drop(cold_ez_renderer);

    renderer.set_early_z_policy(EarlyZPolicy::Disabled);
    let pixels_off =
        render_fresh_full_frame(&mut renderer, &scene, 320, 240, TextureFormat::Bgra8Unorm);
    assert!(!renderer.last_early_z_stats().active);
    assert_eq!(
        max_byte_diff(&pixels_off, &pixels_cold_ez),
        0,
        "cold first-frame Early-Z with blur shadow must match Disabled bit-for-bit (0-LSB)"
    );

    renderer.set_early_z_policy(EarlyZPolicy::Auto);
    let pixels_auto =
        render_fresh_full_frame(&mut renderer, &scene, 320, 240, TextureFormat::Bgra8Unorm);
    let ez_stats = renderer.last_early_z_stats();
    assert!(
        ez_stats.active,
        "high-overdraw root-level scene must auto-activate Early-Z: {ez_stats:?}"
    );
    assert!(ez_stats.occluders >= 3);
    assert!(ez_stats.prepass_rects >= 3);
    assert_eq!(
        max_byte_diff(&pixels_off, &pixels_auto),
        0,
        "Early-Z Auto must match Disabled bit-for-bit (0-LSB)"
    );

    // 2. 凹角 `scoop`/`notch` 卡片经混合路径绕过 Early-Z（凹角核排除另由 `early_z` 单测覆盖），保持 0-LSB 等价。
    let concave_snap = mount_snapshot(|| {
        view! {
            <view style="position: relative; width: 240px; height: 180px; background: #1e293b">
                <view style="position: absolute; top: 10px; left: 10px; width: 220px; height: 160px; background: #f59e0b" />
                <view style="position: absolute; top: 24px; left: 24px; width: 192px; height: 132px; background: #0ea5e9; border-radius: 36px; corner-shape: scoop" />
                <view style="position: absolute; top: 44px; left: 44px; width: 152px; height: 92px; background: #ec4899; border-radius: 20px; corner-shape: notch" />
            </view>
        }
    });
    let vp240 = Viewport::new(240.0, 180.0, 1.0).expect("vp");
    let concave_scene = Scene::build(&concave_snap, vp240).expect("concave");
    renderer.resize(RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 240, 180).expect("cfg2"));
    let render240 = |r: &mut GpuRenderer, sc: &Scene, pol: EarlyZPolicy| {
        r.set_early_z_policy(pol);
        render_fresh_full_frame(r, sc, 240, 180, TextureFormat::Bgra8Unorm)
    };
    let c_off = render240(&mut renderer, &concave_scene, EarlyZPolicy::Disabled);
    let c_on = render240(
        &mut renderer,
        &concave_scene,
        EarlyZPolicy::AlwaysWhenEligible,
    );
    assert_eq!(max_byte_diff(&c_off, &c_on), 0);

    // 3. 门禁验证：低过绘场景在 `Auto` 下禁用；存在 `backdrop-filter` 在 `AlwaysWhenEligible` 下也禁用。
    let low_overdraw = mount_snapshot(|| {
        view! {
            <view style="position: relative; width: 240px; height: 180px; background: #ffffff">
                <view style="position: absolute; top: 10px; left: 10px; width: 40px; height: 40px; background: #ef4444" />
                <view style="position: absolute; top: 10px; left: 120px; width: 40px; height: 40px; background: #3b82f6" />
            </view>
        }
    });
    let low_scene = Scene::build(&low_overdraw, vp240).expect("low");
    let _ = render240(&mut renderer, &low_scene, EarlyZPolicy::Auto);
    assert!(!renderer.last_early_z_stats().active);

    let bf_overdraw = mount_snapshot(|| {
        view! {
            <view style="position: relative; width: 240px; height: 180px; background: #0f172a">
                <view style="position: absolute; top: 8px; left: 8px; width: 224px; height: 164px; background: #dc2626" />
                <view style="position: absolute; top: 20px; left: 20px; width: 200px; height: 140px; background: rgba(255, 255, 255, 0.35); backdrop-filter: blur(6px)" />
            </view>
        }
    });
    let bf_scene = Scene::build(&bf_overdraw, vp240).expect("bf");
    let _ = render240(&mut renderer, &bf_scene, EarlyZPolicy::AlwaysWhenEligible);
    assert!(!renderer.last_early_z_stats().active);

    drop(renderer);
    assert_eq!(dev.live_resource_counts(), baseline);
}
