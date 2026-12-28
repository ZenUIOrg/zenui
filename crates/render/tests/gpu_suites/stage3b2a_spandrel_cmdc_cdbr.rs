//! Stage 3B-2A 端到端 GPU 回归套件（挂入 `tests/gpu.rs` 串行执行）：
//! 1. Spandrel `96×96×32 R16Float` 3D LUT + 八分象限交换 `GL10` 四角独立外阴影、`inset` 内阴影
//!    （含塌缩洞短路与边框在阴影之上的 CSS 绘制序）及椭圆模糊阴影安全回退；
//! 2. 形式化阴影环脏区谓词：主目标 `PersistentTarget` 局部更新在 `cutout_bounds.inset(1px)` 内
//!    真正跳过外阴影并与冷全帧严格 0-LSB 一致，且圆角边缘与离屏不透明度组绝不误跳过；
//! 3. CMDC（512 B 不透明支配剔除）：全不透明弹窗遮挡背景卡片时真实剔除被遮挡原语且与参考帧 0-LSB 一致；
//! 4. 全影响域 CDBR：4×4 卡片网格绘制段数由 >50 段压缩至个位数，同时严格保序重叠元素。

use super::*;
use zenui_render::PersistentTarget;
use zenui_render::zenui_gpu::{LiveResourceCounts, RenderDevice, TextureFormat};

fn stage3b2a_env() -> SceneEnv {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("bg");
    theme
        .set(
            TokenId::Color(ColorToken::Surface),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("surface");
    SceneEnv::default().with_theme(theme)
}

fn read_persistent_rgba(
    ctx: &GpuContext,
    persistent: &PersistentTarget,
    w: u16,
    h: u16,
) -> Vec<u8> {
    let px = Pixels::read(ctx, persistent.texture().expect("persistent tex"), w, h);
    let mut out = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            let p = px.at(x, y);
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    out
}

fn render_full_rgba(ctx: &GpuContext, sc: &Scene, w: u16, h: u16) -> (Vec<u8>, GpuRenderer) {
    let mut renderer = GpuRenderer::new(
        ctx,
        RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("cfg"),
    );
    let mut paint = PaintCache::new();
    let mut persistent = PersistentTarget::new();
    let mut encoder = ctx.device().create_command_encoder(&Default::default());
    let stats = renderer
        .render_prepared_persistent(sc, &mut paint, &mut persistent, &mut encoder)
        .expect("render full");
    ctx.backend_device()
        .finish_and_submit_encoder(encoder)
        .expect("submit full");
    persistent.commit_submitted(1, !stats.partial_encode());
    paint.commit();
    let rgba = read_persistent_rgba(ctx, &persistent, w, h);
    (rgba, renderer)
}

#[test]
fn stage3b2a_spandrel_4corner_and_inset_shadows_zero_vello_and_accurate() {
    let Some(ctx) = context() else {
        return;
    };
    let env = stage3b2a_env();
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="canvas"
                style="width: 360px; height: 220px; background-color: #ffffff; position: relative"
            >
                // 1. 非对称 4 角模糊外阴影（TL=24px, TR=4px, BR=16px, BL=0px -> LUT 域）
                <view
                    aria:label="asym-blur-outer"
                    style="position: absolute; left: 20px; top: 20px; width: 80px; height: 60px; background-color: #f8fafc; border-top-left-radius: 24px; border-top-right-radius: 4px; border-bottom-right-radius: 16px; border-bottom-left-radius: 0px; box-shadow: 0px 0px 12px 0px rgba(0, 0, 0, 0.7)"
                />
                // 2. 大半径 r/sigma = 12.0 > 4.0（命中八分象限交换 GL10 路径）
                <view
                    aria:label="gl10-large-radius"
                    style="position: absolute; left: 130px; top: 20px; width: 80px; height: 80px; background-color: #ffffff; border-radius: 36px; box-shadow: 0px 0px 6px 0px rgba(0, 0, 255, 0.85)"
                />
                // 3. 模糊 inset 内阴影 + 实线边框（验证背景 -> 内阴影 -> 边框精确 CSS 绘制序）
                <view
                    aria:label="inset-blur-card"
                    style="position: absolute; left: 240px; top: 20px; width: 96px; height: 64px; background-color: #ffffff; border: 4px solid #00ff00; border-radius: 12px; box-shadow: inset 0px 8px 12px 0px rgba(255, 0, 0, 0.8)"
                />
                // 4. 塌缩洞 inset 内阴影（spread=30 > half_dim -> 短路为实心 padding_box 填充）
                <view
                    aria:label="inset-collapsed"
                    style="position: absolute; left: 20px; top: 120px; width: 60px; height: 50px; background-color: #ffffff; border: 4px solid #000000; border-radius: 10px; box-shadow: inset 0px 0px 8px 30px rgba(0, 0, 255, 0.6)"
                />
                // 5. 锐利 inset 内阴影（无模糊，精确 padding \ hole 差集）
                <view
                    aria:label="inset-sharp"
                    style="position: absolute; left: 120px; top: 120px; width: 80px; height: 50px; background-color: #ffffff; border-radius: 8px; box-shadow: inset 6px 6px 0px 0px rgba(255, 0, 255, 1.0)"
                />
            </view>
        }
    })
    .expect("mount spandrel scene");

    let snap = app.presentation().expect("snap");
    let vp = Viewport::new(360.0, 220.0, 1.0).expect("vp");
    let sc = Scene::build_with(&snap, vp, &env, &InteractionPaths::default()).expect("sc");
    let (rgba, renderer) = render_full_rgba(&ctx, &sc, 360, 220);

    assert!(
        renderer.last_sparse_strip_count() == 0 && renderer.last_isolation_layer_count() == 0,
        "4-corner circular outer shadows + blurred/sharp/collapsed inset shadows must stay pure Tier-0 SDF"
    );
    let (_, shadows) = renderer.last_sdf_instance_counts();
    assert!(
        shadows >= 4,
        "expected >= 4 native SDF shadow instances (3 blur + 1 sharp inset), got {shadows}"
    );

    let at = |x: u32, y: u32| -> [u8; 4] {
        let off = ((y * 360 + x) * 4) as usize;
        rgba[off..off + 4].try_into().unwrap()
    };

    // 1. 非对称外阴影：BL 尖角外侧 (19, 80) 阴影显著深于 TL 24px 大圆角外侧 (21, 21)。
    let tl_corner_shadow = at(21, 21);
    let bl_corner_shadow = at(19, 80);
    assert!(
        bl_corner_shadow[0] < tl_corner_shadow[0],
        "sharp BL corner must cast denser shadow than r=24 TL corner: bl={bl_corner_shadow:?} tl={tl_corner_shadow:?}"
    );

    // 2. GL10 大半径外阴影：圆弧外侧 (170, 18) 有明显蓝色阴影，圆内 (170, 60) 保持纯白。
    let gl10_halo = at(170, 18);
    assert!(
        gl10_halo[2] > gl10_halo[0] + 20,
        "GL10 r/sigma=12 outer shadow must paint visible blue halo at (170, 18), got {gl10_halo:?}"
    );
    assert_eq!(
        at(170, 60),
        [255, 255, 255, 255],
        "GL10 card interior must remain clean white"
    );

    // 3. 模糊 inset 内阴影：顶部内边距内 (288, 26) 呈明显红色；4px 顶边 (288, 22) 呈纯绿边框压在内阴影之上；
    //    边框外侧 (288, 17) 保持纯白无渗漏。
    let inset_top_glow = at(288, 26);
    assert!(
        inset_top_glow[0] > 200 && inset_top_glow[1] < 160,
        "blurred inset shadow must paint red glow inside top padding_box, got {inset_top_glow:?}"
    );
    assert_eq!(
        at(288, 22),
        [0, 255, 0, 255],
        "CSS border must paint strictly above inset box-shadow"
    );
    assert_eq!(
        at(288, 17),
        [255, 255, 255, 255],
        "inset shadow must never leak outside border box"
    );

    // 4. 塌缩洞 inset 短路：padding_box 中心 (50, 145) 均匀混合蓝色（0.6 蓝叠纯白 -> R/G ≈ 102, B = 255）。
    let collapsed = at(50, 145);
    assert!(
        collapsed[2] == 255 && collapsed[0] < 115 && collapsed[0] > 90,
        "collapsed inset hole must short-circuit to uniform solid padding_box fill, got {collapsed:?}"
    );
    assert_eq!(
        at(50, 122),
        [0, 0, 0, 255],
        "border must paint above collapsed inset fill"
    );

    // 5. 锐利 inset 内阴影：左内带 (122, 145) 纯品红，内部洞中心 (165, 150) 纯白。
    assert_eq!(at(122, 145), [255, 0, 255, 255]);
    assert_eq!(at(165, 150), [255, 255, 255, 255]);

    // 6. 负面守卫：椭圆圆角模糊阴影显式路由回退路径（不进圆形 3D LUT）并正确绘制可见像素。
    let mut app_ell = Runtime::new();
    app_ell
        .mount(|| {
            view! {
                <view
                    aria:label="canvas"
                    style="width: 160px; height: 120px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="elliptical-shadow"
                        style="position: absolute; left: 30px; top: 30px; width: 100px; height: 60px; background-color: #ffffff; border-radius: 30px / 10px; box-shadow: 0px 0px 10px 0px rgba(0, 0, 0, 0.8)"
                    />
                </view>
            }
        })
        .expect("mount elliptical");
    let sc_ell = Scene::build_with(
        &app_ell.presentation().expect("snap ell"),
        Viewport::new(160.0, 120.0, 1.0).expect("vp ell"),
        &env,
        &InteractionPaths::default(),
    )
    .expect("sc ell");
    let (rgba_ell, r_ell) = render_full_rgba(&ctx, &sc_ell, 160, 120);
    assert!(
        r_ell.last_sdf_instance_counts().1 == 0 && r_ell.last_isolation_layer_count() > 0,
        "elliptical blurred shadow must bypass circular Spandrel 3D LUT and execute natively via SparseStrips + IsolationLayerEngine blur (zero Vello)"
    );
    let ell_shadow_px =
        &rgba_ell[((27 * 160 + 80) * 4) as usize..((27 * 160 + 80) * 4 + 4) as usize];
    assert!(
        ell_shadow_px[0] < 220,
        "elliptical shadow fallback must still paint visible shadow, got {ell_shadow_px:?}"
    );
    drop(renderer);
    drop(r_ell);
    assert_eq!(
        ctx.backend_device().live_resource_counts(),
        LiveResourceCounts::ZERO
    );
}

#[test]
fn stage3b2a_shadow_ring_dirty_predicate_skips_outer_shadow_with_0_lsb_parity() {
    let Some(ctx) = context() else {
        return;
    };
    let env = stage3b2a_env();
    let w = 360u16;
    let h = 280u16;
    let vp = Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp");
    let mut app = Runtime::new();
    app.mount(|| {
        let inner_active = signal(false);
        let corner_active = signal(false);
        view! {
            <view
                aria:label="canvas"
                style="width: 360px; height: 280px; background-color: #f8fafc; position: relative"
            >
                <view
                    aria:label="shadow-card"
                    style="position: absolute; left: 50px; top: 40px; width: 240px; height: 180px; background-color: #ffffff; border-radius: 20px; box-shadow: 0px 10px 24px 0px rgba(0, 0, 0, 0.45)"
                >
                    // 严格位于 `cutout_bounds.inset(1.0px)` 内部的中心按钮
                    <button
                        aria:label="center-btn"
                        style="position: absolute; left: 80px; top: 70px; width: 80px; height: 40px; border-radius: 6px"
                        style:background-color={move || String::from(if inner_active.get() { "#ef4444" } else { "#2563eb" })}
                        on:click={move |_| inner_active.set(true)}
                    />
                    // 紧贴左上 20px 圆角边缘的按钮（脏区跨过圆角弧外侧，绝不可误跳过外阴影）
                    <button
                        aria:label="corner-btn"
                        style="position: absolute; left: 0px; top: 0px; width: 20px; height: 20px"
                        style:background-color={move || String::from(if corner_active.get() { "#22c55e" } else { "#eab308" })}
                        on:click={move |_| corner_active.set(true)}
                    />
                </view>
            </view>
        }
    })
    .expect("mount shadow ring scene");

    let mut scene_cache = SceneCache::new();
    let paths = InteractionPaths::default();
    let mut renderer = GpuRenderer::new(
        &ctx,
        RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("cfg"),
    );
    let mut paint = PaintCache::new();
    let mut persistent = PersistentTarget::new();

    // Frame 1: 全帧建立基线。
    let u1 = app.presentation_update().expect("u1");
    let sc1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp,
        &env,
        &paths,
        &mut scene_cache,
    )
    .expect("sc1");
    {
        let mut enc = ctx.device().create_command_encoder(&Default::default());
        let st = renderer
            .render_prepared_persistent(&sc1, &mut paint, &mut persistent, &mut enc)
            .expect("f1");
        ctx.backend_device()
            .finish_and_submit_encoder(enc)
            .expect("submit f1");
        persistent.commit_submitted(1, !st.partial_encode());
        paint.commit();
        assert_eq!(renderer.last_sparse_strip_count(), 0);
        assert_eq!(renderer.last_shadow_ring_skipped(), 0);
        assert_eq!(renderer.last_sdf_instance_counts().1, 1);
    }

    // Frame 2: 点击中心按钮 -> 局部更新严格落入 `cutout_bounds.inset(1px)` -> 外阴影跳过且 0-LSB 严格一致！
    let center_id = u1
        .snapshot()
        .find_label("center-btn")
        .expect("center-btn")
        .id();
    app.click_node(center_id).expect("click center");
    let u2 = app.presentation_update().expect("u2");
    let sc2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp,
        &env,
        &paths,
        &mut scene_cache,
    )
    .expect("sc2");
    {
        let mut enc = ctx.device().create_command_encoder(&Default::default());
        let st = renderer
            .render_prepared_persistent(&sc2, &mut paint, &mut persistent, &mut enc)
            .expect("f2");
        ctx.backend_device()
            .finish_and_submit_encoder(enc)
            .expect("submit f2");
        persistent.commit_submitted(2, !st.partial_encode());
        paint.commit();
        assert!(
            st.partial_encode(),
            "center button update must use partial encode"
        );
        assert_eq!(renderer.last_sparse_strip_count(), 0);
        assert_eq!(
            renderer.last_shadow_ring_skipped(),
            1,
            "outer shadow must be skipped when clear_rects strictly lie inside cutout_bounds.inset(1px)"
        );
        assert_eq!(
            renderer.last_sdf_instance_counts().1,
            0,
            "skipped outer shadow must emit zero GPU shadow instances"
        );
    }
    let partial_f2 = read_persistent_rgba(&ctx, &persistent, w, h);
    let (full_f2, _) = render_full_rgba(&ctx, &sc2, w, h);
    assert_eq!(
        partial_f2, full_f2,
        "shadow-ring skipped partial update must be strictly 0-LSB identical to full-frame render"
    );

    // Frame 3: 点击左上角按钮 -> 脏区触及圆角弧外侧 -> 外阴影不得跳过，且 0-LSB 严格一致！
    let corner_id = u2
        .snapshot()
        .find_label("corner-btn")
        .expect("corner-btn")
        .id();
    app.click_node(corner_id).expect("click corner");
    let u3 = app.presentation_update().expect("u3");
    let sc3 = Scene::build_cached_with_delta(
        u3.snapshot(),
        u3.delta(),
        vp,
        &env,
        &paths,
        &mut scene_cache,
    )
    .expect("sc3");
    {
        let mut enc = ctx.device().create_command_encoder(&Default::default());
        let st = renderer
            .render_prepared_persistent(&sc3, &mut paint, &mut persistent, &mut enc)
            .expect("f3");
        ctx.backend_device()
            .finish_and_submit_encoder(enc)
            .expect("submit f3");
        persistent.commit_submitted(3, !st.partial_encode());
        paint.commit();
        assert!(
            st.partial_encode(),
            "corner button update must use partial encode"
        );
        assert_eq!(
            renderer.last_shadow_ring_skipped(),
            0,
            "clear_rect touching rounded corner arc must never skip outer shadow"
        );
        assert_eq!(renderer.last_sdf_instance_counts().1, 1);
    }
    let partial_f3 = read_persistent_rgba(&ctx, &persistent, w, h);
    let (full_f3, _) = render_full_rgba(&ctx, &sc3, w, h);
    assert_eq!(
        partial_f3, full_f3,
        "corner-touching partial update must be strictly 0-LSB identical to full-frame render"
    );
}

#[test]
fn stage3b2a_cmdc_culls_occluded_draws_behind_opaque_modal_with_0_lsb_parity() {
    let Some(ctx) = context() else {
        return;
    };
    let env = stage3b2a_env();
    let w = 320u16;
    let h = 240u16;
    let vp = Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));

    let build_dashboard = |include_occluded: bool| -> Scene {
        let mut app = Runtime::new();
        app.mount(move || {
            view! {
                <view
                    aria:label="root"
                    style="width: 320px; height: 240px; background-color: #f1f5f9; position: relative"
                >
                    // 被弹窗完全遮挡的 4 张背景卡片（坐标严格位于弹窗内缩 16px 内）
                    <view
                        aria:label="occ-group"
                        style="position: absolute; left: 0px; top: 0px; width: 320px; height: 240px"
                        style:display={move || String::from(if include_occluded { "flex" } else { "none" })}
                    >
                        <view style="position: absolute; left: 60px; top: 50px; width: 70px; height: 40px; background-color: #ef4444; border-radius: 6px">
                            <text style="color: #ffffff">"Hidden A"</text>
                        </view>
                        <view style="position: absolute; left: 150px; top: 50px; width: 70px; height: 40px; background-color: #22c55e; border-radius: 6px">
                            <text style="color: #ffffff">"Hidden B"</text>
                        </view>
                        <view style="position: absolute; left: 60px; top: 110px; width: 70px; height: 40px; background-color: #3b82f6; border-radius: 6px">
                            <text style="color: #ffffff">"Hidden C"</text>
                        </view>
                        <view style="position: absolute; left: 150px; top: 110px; width: 70px; height: 40px; background-color: #a855f7; border-radius: 6px">
                            <text style="color: #ffffff">"Hidden D"</text>
                        </view>
                    </view>
                    // 仅被部分遮挡的边界卡片（左半侧露出，绝不可被剔除）
                    <view
                        aria:label="partial-card"
                        style="position: absolute; left: 10px; top: 80px; width: 60px; height: 50px; background-color: #f97316; border-radius: 6px"
                    />
                    // 前景全不透明圆角弹窗，覆盖 [30..270, 20..200]
                    <view
                        aria:label="opaque-modal"
                        style="position: absolute; left: 30px; top: 20px; width: 240px; height: 180px; background-color: #0f172a; border-radius: 12px"
                    >
                        <text style="color: #ffffff; padding: 12px">"Modal Title"</text>
                    </view>
                </view>
            }
        })
        .expect("mount cmdc");
        let mut sc_cache = SceneCache::with_text_assets(assets.clone()).expect("cache");
        Scene::build_cached(
            &app.presentation().expect("snap"),
            vp,
            &env,
            &InteractionPaths::default(),
            &mut sc_cache,
        )
        .expect("scene")
    };

    let sc_with_occ = build_dashboard(true);
    let sc_ref = build_dashboard(false);

    let (rgba_occ, r_occ) = render_full_rgba(&ctx, &sc_with_occ, w, h);
    let (rgba_ref, r_ref) = render_full_rgba(&ctx, &sc_ref, w, h);

    assert_eq!(r_occ.last_sparse_strip_count(), 0);
    assert_eq!(r_ref.last_sparse_strip_count(), 0);
    assert!(
        r_occ.last_cmdc_culled_draws() >= 8,
        "CMDC must cull occluded quads and text sprites behind opaque modal, got {}",
        r_occ.last_cmdc_culled_draws()
    );
    assert_eq!(
        rgba_occ, rgba_ref,
        "CMDC culling must produce strictly 0-LSB identical pixels including partially exposed cards"
    );
}

#[test]
fn stage3b2a_cdbr_collapses_card_grid_draw_runs_and_preserves_overlap_zorder() {
    let Some(ctx) = context() else {
        return;
    };
    let env = stage3b2a_env();
    let w = 440u16;
    let h = 360u16;
    let vp = Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="grid-root"
                style="width: 440px; height: 360px; background-color: #f8fafc; position: relative"
            >
                // 4×3 = 12 张互不相交的带阴影与文字卡片（未重排时每卡 3 段 -> 37 段；CDBR 应压缩至 <= 6 段）
                <view style="position: absolute; left: 20px; top: 20px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C0"</text></view>
                <view style="position: absolute; left: 120px; top: 20px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C1"</text></view>
                <view style="position: absolute; left: 220px; top: 20px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C2"</text></view>
                <view style="position: absolute; left: 320px; top: 20px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C3"</text></view>

                <view style="position: absolute; left: 20px; top: 100px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C4"</text></view>
                <view style="position: absolute; left: 120px; top: 100px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C5"</text></view>
                <view style="position: absolute; left: 220px; top: 100px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C6"</text></view>
                <view style="position: absolute; left: 320px; top: 100px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C7"</text></view>

                <view style="position: absolute; left: 20px; top: 180px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C8"</text></view>
                <view style="position: absolute; left: 120px; top: 180px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"C9"</text></view>
                <view style="position: absolute; left: 220px; top: 180px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"CA"</text></view>
                <view style="position: absolute; left: 320px; top: 180px; width: 76px; height: 52px; background-color: #ffffff; border: 1px solid #cbd5e1; border-radius: 8px; box-shadow: 0px 2px 4px 0px rgba(0,0,0,0.2); padding: 6px"><text style="color: #0f172a">"CB"</text></view>

                // 底部重叠测试对：底层文字卡片 + 压在其上的半透明绿色叠卡（绝不可颠倒 Z-order）
                <view style="position: absolute; left: 20px; top: 270px; width: 120px; height: 50px; background-color: #1e293b; border-radius: 6px; padding: 8px">
                    <text style="color: #ffffff">"UNDER"</text>
                </view>
                <view style="position: absolute; left: 20px; top: 270px; width: 120px; height: 50px; background-color: rgba(0, 200, 0, 0.5); border-radius: 6px" />
            </view>
        }
    })
    .expect("mount cdbr grid");

    let mut sc_cache = SceneCache::with_text_assets(assets).expect("cache");
    let sc = Scene::build_cached(
        &app.presentation().expect("snap"),
        vp,
        &env,
        &InteractionPaths::default(),
        &mut sc_cache,
    )
    .expect("sc");
    let (rgba, renderer) = render_full_rgba(&ctx, &sc, w, h);

    assert_eq!(renderer.last_sparse_strip_count(), 0);
    let (quads, shadows) = renderer.last_sdf_instance_counts();
    let sprites = renderer.last_sdf_sprite_count();
    let runs = renderer.last_sdf_draw_run_count();
    assert!(quads >= 15, "expected >= 15 quads, got {quads}");
    assert_eq!(shadows, 12, "expected 12 card shadows, got {shadows}");
    assert!(
        sprites >= 24,
        "expected >= 24 text glyph sprites, got {sprites}"
    );
    assert!(
        runs <= 7,
        "CDBR must coalesce 12-card grid + overlap pair into <= 7 draw runs (got {runs})"
    );

    // 验证重叠绿卡正确压在底层深色卡文字之上（绿色通道 > 100 且无纯白未混文字穿透）。
    let mut green_over_text = false;
    for y in 278..306u32 {
        for x in 28..100u32 {
            let off = ((y * u32::from(w) + x) * 4) as usize;
            let px = &rgba[off..off + 4];
            assert!(
                px[0] <= 140 && px[2] <= 140,
                "translucent green overlay must remain above white text at ({x},{y}), got {px:?}"
            );
            if px[1] > 140 {
                green_over_text = true;
            }
        }
    }
    assert!(
        green_over_text,
        "expected blended green-over-white text pixels inside overlapping card"
    );
}
