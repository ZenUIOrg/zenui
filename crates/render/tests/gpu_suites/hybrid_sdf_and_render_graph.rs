//! 混合 GPU-Native SDF 管线与 Render-Graph v2 像素回归测试：
//! 验证圆角/边框/2-stop 线性渐变/解析高斯外阴影（含透明背景边框盒挖空）、
//! `Pre-SDF -> Single Vello -> Post-SDF` 跨阶段 Z-order、格式热切换重建以及
//! `PersistentTarget` 局部编码零像素差分。

use super::*;
use zenui_render::PersistentTarget;

#[test]
fn hybrid_sdf_rounded_borders_gradients_shadows_zorder_and_partial_parity() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        let hover_bg = signal(false);
        view! {
            <view
                aria:label="canvas"
                style="width: 320px; height: 220px; background-color: #ffffff; position: relative"
            >
                // 1. Pre-SDF 圆角卡片 + 实线边框 + 解析高斯外阴影 + 内部文字（SplitSdfAndVello）
                <view
                    aria:label="card"
                    style="position: absolute; left: 20px; top: 20px; width: 120px; height: 70px; background-color: #f0f4ff; border: 2px solid #2040a0; border-radius: 12px; box-shadow: 0px 6px 12px 0px rgba(0, 0, 0, 0.35); padding: 10px"
                >
                    <text style="color: #111111">"Hello SDF"</text>
                </view>
                // 2. Post-SDF 悬浮遮盖块：压在卡片文字右半侧之上，验证 Pre-SDF -> Vello -> Post-SDF 精确 Z-order
                <view
                    aria:label="overlay-chip"
                    style="position: absolute; left: 90px; top: 30px; width: 40px; height: 30px; background-color: #ff2020; border-radius: 6px"
                />
                // 3. 2-stop sRGB 线性渐变胶囊
                <view
                    aria:label="grad-pill"
                    style="position: absolute; left: 170px; top: 20px; width: 120px; height: 40px; border-radius: 20px; background-image: linear-gradient(90deg, #ff0000, #0000ff)"
                />
                // 4. 透明背景 + 解析模糊外阴影：验证边框盒内部精确挖空（不染阴影色）
                <view
                    aria:label="hollow-shadow"
                    style="position: absolute; left: 170px; top: 90px; width: 60px; height: 40px; background-color: transparent; border-radius: 8px; box-shadow: 0px 0px 10px 4px rgba(255, 0, 0, 0.8)"
                />
                // 5. 动态颜色纯 SDF 卡片：通过公开点击事件驱动 PersistentTarget 局部编码零像素差分
                <button
                    aria:label="dynamic-card"
                    style="position: absolute; left: 20px; top: 130px; width: 100px; height: 50px; border-radius: 10px; border: 2px solid #000000"
                    style:background-color={move || String::from(if hover_bg.get() { "#00cc44" } else { "#2266ee" })}
                    on:click={move |_| hover_bg.set(true)}
                />
            </view>
        }
    })
    .expect("mount hybrid sdf scene");

    let viewport = Viewport::new(320.0, 220.0, 1.0).expect("viewport");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut scene_cache = SceneCache::with_text_assets(assets).expect("scene cache");
    let env = test_env();
    let paths = InteractionPaths::default();

    let u1 = app.presentation_update().expect("u1");
    let sc1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        viewport,
        &env,
        &paths,
        &mut scene_cache,
    )
    .expect("sc1");

    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 320, 220).expect("cfg"),
    );
    let mut paint = PaintCache::new();
    let mut persistent = PersistentTarget::new();

    // Frame 1: 全帧写入 PersistentTarget，验证原生 SDF 实例真实发射。
    {
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&sc1, &mut paint, &mut persistent, &mut encoder)
            .expect("render frame 1");
        context.queue().submit([encoder.finish()]);
        persistent.commit_submitted(1, !stats.partial_encode());
        paint.commit();
        let (quads, shadows) = renderer.last_sdf_instance_counts();
        assert!(
            quads >= 5,
            "hybrid SDF pipeline must emit rounded/gradient/border quads, got {quads}"
        );
        assert!(
            shadows >= 2,
            "hybrid SDF pipeline must emit analytical blurred shadows, got {shadows}"
        );
    }

    let px1 = Pixels::read(
        &context,
        persistent.texture().expect("persistent tex"),
        320,
        220,
    );

    // 验证 Post-SDF 红色悬浮块压在卡片文字之上（中心像素严格纯红）。
    assert_eq!(
        px1.at(110, 45),
        bgra([255, 32, 32, 255]),
        "Post-SDF overlay chip must composite above Vello text"
    );
    // 验证 2-stop 线性渐变左偏红、右偏蓝、中间过渡。
    let grad_left = px1.at(180, 40);
    let grad_mid = px1.at(230, 40);
    let grad_right = px1.at(280, 40);
    assert!(
        grad_left[2] > 200 && grad_left[0] < 60,
        "left red: {grad_left:?}"
    );
    assert!(
        grad_right[0] > 200 && grad_right[2] < 60,
        "right blue: {grad_right:?}"
    );
    assert!(
        (90..=165).contains(&grad_mid[0]) && (90..=165).contains(&grad_mid[2]),
        "midpoint gradient blend: {grad_mid:?}"
    );
    // 验证透明背景外阴影内部精确挖空（保持纯白底），外部有柔和红晕。
    assert_eq!(
        px1.at(200, 110),
        bgra([255, 255, 255, 255]),
        "transparent box interior must be cut out from outer shadow"
    );
    let halo = px1.at(200, 84);
    assert!(
        halo[2] > halo[1] + 20,
        "outer blurred shadow halo must be visible outside hollow box, got {halo:?}"
    );

    // Frame 2: 仅变更 dynamic-card 背景色 -> 走 PersistentTarget 局部编码并要求零像素差分。
    app.click_label("dynamic-card").expect("click dynamic-card");
    let u2 = app.presentation_update().expect("u2");
    let sc2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        viewport,
        &env,
        &paths,
        &mut scene_cache,
    )
    .expect("sc2");
    {
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&sc2, &mut paint, &mut persistent, &mut encoder)
            .expect("render frame 2 partial");
        context.queue().submit([encoder.finish()]);
        persistent.commit_submitted(2, !stats.partial_encode());
        paint.commit();
        assert!(
            stats.partial_encode(),
            "dynamic-card color change must take partial encode fast path (full_rebuild={}, damage={:?}, layout_full={}, ops={}, sdf={:?})",
            stats.full_rebuild(),
            stats.damage(),
            sc2.layout_stats().full_rebuilds(),
            stats.ops_encoded(),
            renderer.last_sdf_instance_counts(),
        );
        let (p_quads, p_shadows) = renderer.last_sdf_instance_counts();
        assert!(
            p_quads <= 2 && p_shadows == 0,
            "partial encode of dynamic-card should only emit damaged SDF quads, got ({p_quads}, {p_shadows})"
        );
    }
    let px2_partial = Pixels::read(
        &context,
        persistent.texture().expect("persistent tex"),
        320,
        220,
    );
    let px2_full = render(&context, &sc2, wgpu::TextureFormat::Bgra8Unorm, 320, 220);
    assert_eq!(
        px2_partial.differing(&px2_full),
        Vec::new(),
        "hybrid SDF partial encode on PersistentTarget must match full render pixel-for-pixel"
    );
    assert_eq!(
        px2_partial.at(70, 155),
        bgra([0, 204, 68, 255]),
        "dynamic card must reflect updated SDF color"
    );

    // 格式热切换 Bgra8Unorm -> Bgra8UnormSrgb：验证 SdfPipelines 按目标格式自动重建且正确渲染。
    renderer.resize(
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8UnormSrgb, 320, 220).expect("srgb cfg"),
    );
    let px_srgb = render_into(
        &context,
        &mut renderer,
        &sc2,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        320,
        220,
    );
    let mid_srgb = px_srgb.at(230, 40);
    assert!(
        mid_srgb[0] > 160 && mid_srgb[2] > 160,
        "sRGB view must apply hardware transfer encode identically on SDF path, got {mid_srgb:?}"
    );
}

#[test]
fn hybrid_sdf_partial_pill_mixed_radii_and_flush_clip_fractional_dpi() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="root"
                style="width: 300px; height: 220px; background-color: #ffffff; position: relative"
            >
                // 1. 200x100 半拱形圆角（CSS 叠角缩减后 r = [100, 100, 0, 0] > min(w, h)/2 = 50）
                <view
                    aria:label="arch"
                    style="position: absolute; left: 10px; top: 10px; width: 200px; height: 100px; background-color: #0044ff; border-radius: 9999px 9999px 0px 0px"
                />
                // 2. 齐平 overflow: hidden 裁剪盒（逻辑宽 51px 在 1.5x DPI 下右缘落于 91.5px 小数物理边界）
                <view
                    aria:label="flush-clip"
                    style="position: absolute; left: 10px; top: 120px; width: 51px; height: 40px; overflow: hidden"
                >
                    <view
                        aria:label="flush-child"
                        style="width: 51px; height: 40px; background-color: #ff0000; border-radius: 8px 8px 0px 0px"
                    />
                </view>
                // 3. 大圆角窄模糊外阴影：验证 u = sqrt(r - dy) 16 段积分精度与内部精确挖空
                <view
                    aria:label="big-radius-shadow"
                    style="position: absolute; left: 100px; top: 120px; width: 100px; height: 80px; background-color: transparent; border-radius: 40px; box-shadow: 0px 0px 4px 0px rgba(0, 0, 0, 1)"
                />
            </view>
        }
    })
    .expect("mount sdf geometry scene");

    let snap = app.presentation().expect("snapshot");
    let sc_1x = scene(&snap, 300.0, 220.0, 1.0);
    let mut renderer_1x = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 300, 220).expect("cfg"),
    );
    let px_1x = render_into(
        &context,
        &mut renderer_1x,
        &sc_1x,
        wgpu::TextureFormat::Bgra8Unorm,
        300,
        220,
    );
    assert!(renderer_1x.last_sdf_instance_counts().0 >= 3);
    // 半拱左上角 (10+12, 10+12) = (22, 22) 距圆心 (110, 110) 距离 ~124.5 > 100，应保持纯白背景。
    assert_eq!(
        px_1x.at(22, 22),
        bgra([255, 255, 255, 255]),
        "partial-pill arch top-left corner outside r=100 arc must stay white"
    );
    // 半拱顶部中点 (110, 15) 与底角 (12, 108)/(208, 108) 均须为纯蓝（r=0 底角严禁被错误削圆）。
    assert_eq!(px_1x.at(110, 15), bgra([0, 68, 255, 255]));
    assert_eq!(px_1x.at(12, 108), bgra([0, 68, 255, 255]));
    assert_eq!(px_1x.at(208, 108), bgra([0, 68, 255, 255]));
    // 大圆角透明阴影内部中心纯白挖空，外侧圆弧邻域有清晰暗影。
    assert_eq!(px_1x.at(150, 160), bgra([255, 255, 255, 255]));
    let arc_outside = px_1x.at(111, 131);
    assert!(
        arc_outside[0] < 245,
        "large-radius narrow blurred shadow should be visible just outside corner arc, got {arc_outside:?}"
    );

    // 1.5x 小数 DPI 下验证齐平 overflow 裁剪右缘物理坐标 x = (10 + 51) * 1.5 = 91.5：
    // 像素 x=91（覆盖 [91.0, 92.0]）与纯红子盒相交面积恰为 0.5，在白底上必须混合为 [255, 128, 128]（±2 LSB），
    // 绝不能因 `cov * clip_cov` 二次相乘退化成 ~0.25 浅粉边（G/B ≈ 191）。
    let sc_15x = scene(&snap, 300.0, 220.0, 1.5);
    let px_15x = render(&context, &sc_15x, wgpu::TextureFormat::Bgra8Unorm, 450, 330);
    let seam_px = px_15x.at(91, 220);
    assert!(
        seam_px[2] == 255 && (124..=132).contains(&seam_px[1]) && (124..=132).contains(&seam_px[0]),
        "flush overflow clip at 1.5x DPI must have exact 0.5 coverage (~128 G/B), got {seam_px:?}"
    );
}

#[test]
fn hybrid_sdf_offscreen_filter_bleed_and_backdrop_partial_parity() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        let active = signal(false);
        view! {
            <view
                aria:label="canvas"
                style="width: 300px; height: 200px; background-color: #ffffff; position: relative"
            >
                // 滤镜源盒（left=20..60）带向右 40px drop-shadow 外溢到 x=60..100
                <view
                    aria:label="filter-src"
                    style="position: absolute; left: 20px; top: 20px; width: 40px; height: 40px; background-color: #222222; filter: drop-shadow(40px 0px 0px rgb(0, 0, 255))"
                />
                // 后绘制的红色 SDF 卡片压在 drop-shadow 外溢区域（x=70..110）之上，必须盖住蓝色阴影！
                <view
                    aria:label="over-shadow-card"
                    style="position: absolute; left: 70px; top: 20px; width: 40px; height: 40px; background-color: #ff0000; border-radius: 4px"
                />
                // 远处独立可点击按钮，触发与 filter-src 不相交的局部编码
                <button
                    aria:label="far-btn"
                    style="position: absolute; left: 20px; top: 120px; width: 80px; height: 40px; border-radius: 6px"
                    style:background-color={move || String::from(if active.get() { "#00aa44" } else { "#4466ee" })}
                    on:click={move |_| active.set(true)}
                />
            </view>
        }
    })
    .expect("mount filter bleed scene");

    let viewport = Viewport::new(300.0, 200.0, 1.0).expect("viewport");
    let mut scene_cache = SceneCache::new();
    let env = test_env();
    let paths = InteractionPaths::default();

    let u1 = app.presentation_update().expect("u1");
    let sc1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        viewport,
        &env,
        &paths,
        &mut scene_cache,
    )
    .expect("sc1");

    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 300, 200).expect("cfg"),
    );
    let mut paint = PaintCache::new();
    let mut persistent = PersistentTarget::new();
    {
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&sc1, &mut paint, &mut persistent, &mut encoder)
            .expect("frame 1");
        context.queue().submit([encoder.finish()]);
        persistent.commit_submitted(1, !stats.partial_encode());
        paint.commit();
    }
    let px1 = Pixels::read(
        &context,
        persistent.texture().expect("persistent tex"),
        300,
        200,
    );
    // drop-shadow 在 x=65 处可见纯蓝，而在被后绘红卡覆盖的 x=85 处必须为纯红（绝不可被 Pre-SDF 倒置到阴影下方）。
    assert_eq!(px1.at(65, 40), bgra([0, 0, 255, 255]));
    assert_eq!(px1.at(85, 40), bgra([255, 0, 0, 255]));

    app.click_label("far-btn").expect("click far-btn");
    let u2 = app.presentation_update().expect("u2");
    let sc2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        viewport,
        &env,
        &paths,
        &mut scene_cache,
    )
    .expect("sc2");
    {
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&sc2, &mut paint, &mut persistent, &mut encoder)
            .expect("frame 2 partial");
        context.queue().submit([encoder.finish()]);
        persistent.commit_submitted(2, !stats.partial_encode());
        paint.commit();
        assert!(stats.partial_encode());
    }
    let px2_partial = Pixels::read(
        &context,
        persistent.texture().expect("persistent tex"),
        300,
        200,
    );
    let px2_full = render(&context, &sc2, wgpu::TextureFormat::Bgra8Unorm, 300, 200);
    assert_eq!(
        px2_partial.differing(&px2_full),
        Vec::new(),
        "partial encode with off-damage filter span must match full render pixel-for-pixel"
    );

    // 同理验证含远处 backdrop-filter 的场景局部编码回退纯 Vello，与全帧零像素差分。
    let mut app_bd = Runtime::new();
    app_bd
        .mount(|| {
            let active = signal(false);
            view! {
                <view
                    aria:label="canvas"
                    style="width: 300px; height: 200px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="bg-stripe"
                        style="position: absolute; left: 20px; top: 20px; width: 60px; height: 40px; background-color: #ff4400"
                    />
                    <view
                        aria:label="glass"
                        style="position: absolute; left: 30px; top: 25px; width: 40px; height: 30px; background-color: rgba(255, 255, 255, 0.4); backdrop-filter: blur(4px)"
                    />
                    <button
                        aria:label="bd-btn"
                        style="position: absolute; left: 20px; top: 120px; width: 90px; height: 40px; border-radius: 10px"
                        style:background-color={move || String::from(if active.get() { "#22aa55" } else { "#2255aa" })}
                        on:click={move |_| active.set(true)}
                    />
                </view>
            }
        })
        .expect("mount backdrop scene");
    let mut bd_cache = SceneCache::new();
    let mut bd_paint = PaintCache::new();
    let mut bd_persistent = PersistentTarget::new();
    let bu1 = app_bd.presentation_update().expect("bu1");
    let bsc1 = Scene::build_cached_with_delta(
        bu1.snapshot(),
        bu1.delta(),
        viewport,
        &env,
        &paths,
        &mut bd_cache,
    )
    .expect("bsc1");
    {
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&bsc1, &mut bd_paint, &mut bd_persistent, &mut encoder)
            .expect("bd frame 1");
        context.queue().submit([encoder.finish()]);
        bd_persistent.commit_submitted(1, !stats.partial_encode());
        bd_paint.commit();
        assert_eq!(renderer.last_sdf_instance_counts(), (0, 0));
    }
    app_bd.click_label("bd-btn").expect("click bd-btn");
    let bu2 = app_bd.presentation_update().expect("bu2");
    let bsc2 = Scene::build_cached_with_delta(
        bu2.snapshot(),
        bu2.delta(),
        viewport,
        &env,
        &paths,
        &mut bd_cache,
    )
    .expect("bsc2");
    {
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&bsc2, &mut bd_paint, &mut bd_persistent, &mut encoder)
            .expect("bd frame 2 partial");
        context.queue().submit([encoder.finish()]);
        bd_persistent.commit_submitted(2, !stats.partial_encode());
        bd_paint.commit();
        assert!(stats.partial_encode());
        assert_eq!(renderer.last_sdf_instance_counts(), (0, 0));
    }
    let bd_partial = Pixels::read(
        &context,
        bd_persistent.texture().expect("bd persistent"),
        300,
        200,
    );
    let bd_full = render(&context, &bsc2, wgpu::TextureFormat::Bgra8Unorm, 300, 200);
    assert_eq!(
        bd_partial.differing(&bd_full),
        Vec::new(),
        "partial encode on backdrop-filter frame must stay pure-Vello for exact full-frame parity"
    );
}

#[test]
fn hybrid_sdf_ops_count_and_calc_background_position_fallback() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="canvas"
                style="width: 200px; height: 120px; background-color: #ffffff; position: relative"
            >
                <view
                    aria:label="visible-card"
                    style="position: absolute; left: 10px; top: 10px; width: 60px; height: 40px; background-color: #2244cc; border-radius: 8px"
                />
                <view
                    aria:label="empty-clip"
                    style="position: absolute; left: 10px; top: 60px; width: 0px; height: 0px; overflow: hidden"
                >
                    <view
                        aria:label="clipped-away"
                        style="width: 30px; height: 30px; background-color: #ff0000"
                    />
                </view>
                <view
                    aria:label="offscreen-card"
                    style="position: absolute; left: 500px; top: 10px; width: 40px; height: 40px; background-color: #00aa00"
                />
            </view>
        }
    })
    .expect("mount pure sdf ops count scene");

    let snap = app.presentation().expect("snapshot");
    let sc = scene(&snap, 200.0, 120.0, 1.0);
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 200, 120).expect("cfg"),
    );
    let mut paint = PaintCache::new();
    let mut persistent = PersistentTarget::new();
    let _ = paint.prepare(&sc);
    let (planned_ops, _) =
        zenui_render::planned_encode_ops_for_target(&sc, &paint, &persistent, 1.0);
    let mut encoder = context.device().create_command_encoder(&Default::default());
    let stats = renderer
        .render_prepared_persistent(&sc, &mut paint, &mut persistent, &mut encoder)
        .expect("render pure sdf");
    context.queue().submit([encoder.finish()]);
    assert_eq!(
        stats.ops_encoded(),
        planned_ops,
        "pure-SDF ops_encoded must match planned_encode_ops_for_target even with empty-clipped and offscreen items"
    );

    // 验证 `background-position: calc(50% - 50px) 0px` 在满盒 2-stop 线性渐变上回退 Vello（零 SDF 误接管）。
    let mut app_calc = Runtime::new();
    app_calc
        .mount(|| {
            view! {
                <view
                    aria:label="calc-grad"
                    style="width: 100px; height: 40px; background-image: linear-gradient(90deg, #ff0000, #0000ff); background-position: calc(50% - 50px) 0px; background-repeat: no-repeat"
                />
            }
        })
        .expect("mount calc-pos grad");
    let snap_calc = app_calc.presentation().expect("snap_calc");
    let sc_calc = scene(&snap_calc, 100.0, 40.0, 1.0);
    let mut r_calc = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 100, 40).expect("cfg"),
    );
    let px_calc = render_into(
        &context,
        &mut r_calc,
        &sc_calc,
        wgpu::TextureFormat::Bgra8Unorm,
        100,
        40,
    );
    assert_eq!(
        r_calc.last_sdf_instance_counts(),
        (0, 0),
        "non-zero length offset in calc(50% - 50px) background-position must fall back to Vello"
    );
    // 向左平移 50px 且 no-repeat：右半区 x=80 处已离开渐变形瓦片，应保留清屏背景而非渐变蓝色。
    assert_eq!(px_calc.at(80, 20), bgra(TEST_PALETTE.background));
}

#[test]
fn wave1_transformed_text_and_fractional_dpi_zero_radius_border() {
    let Some(context) = context() else {
        return;
    };
    // 1. 旋转 90° 的文本须绕开 glifo 标量字号图集，沿垂直方向真实绘制。
    let mut app_text = Runtime::new();
    app_text
        .mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 160px; height: 160px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="rot-wrap"
                        style="position: absolute; left: 40px; top: 40px; width: 80px; height: 24px; transform: rotate(90deg)"
                    >
                        <text style="color: #000000; font-size: 18px">"MMMMMM"</text>
                    </view>
                </view>
            }
        })
        .expect("mount rotated text");
    let snap_t = app_text.presentation().expect("snap_t");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let sc_t = Scene::build_cached(
        &snap_t,
        Viewport::new(160.0, 160.0, 1.0).expect("vp"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc_t");
    let px_t = render(&context, &sc_t, wgpu::TextureFormat::Bgra8Unorm, 160, 160);
    // 围绕中心 (80, 52) 顺时针旋转 90° 后，字符沿 x ≈ 80 向下延伸到 y > 85（未旋转则止步于 y <= 65）。
    let mut ink_below_85 = 0usize;
    for y in 85..135 {
        for x in 65..95 {
            if px_t.at(x, y)[0] < 180 {
                ink_below_85 += 1;
            }
        }
    }
    assert!(
        ink_below_85 > 20,
        "90deg rotated text must render vertically past y=85, got only {ink_below_85} dark pixels"
    );

    // 2. 1.5x 小数 DPI 下无圆角边框（inner_rect.y0 = 11 * 1.5 = 16.5）须走单路径 EvenOdd，
    //    水平与垂直边框拼接行（y = 16）在左边框内（x = 15）必须 100% 实黑零白缝。
    let mut app_bd = Runtime::new();
    app_bd
        .mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 100px; height: 100px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="box"
                        style="position: absolute; left: 10px; top: 10px; width: 40px; height: 40px; border: 1px solid #000000; opacity: 0.99"
                    />
                </view>
            }
        })
        .expect("mount border seam scene");
    let snap_b = app_bd.presentation().expect("snap_b");
    let sc_b = scene(&snap_b, 100.0, 100.0, 1.5);
    let px_b = render(&context, &sc_b, wgpu::TextureFormat::Bgra8Unorm, 150, 150);
    // 物理坐标 (15, 16) 位于左边框与顶边框交汇内部，绝不能因四矩形拆分产生浅灰白缝。
    let corner_px = px_b.at(15, 16);
    assert!(
        corner_px[0] < 32 && corner_px[1] < 32 && corner_px[2] < 32,
        "1.5x DPI 0-radius border corner must be seamless dark black, got {corner_px:?}"
    );
}

#[test]
fn hybrid_sdf_sharp_outer_shadow_exact_set_difference_and_large_arch_aa() {
    let Some(context) = context() else {
        return;
    };

    // 1. 1.5x 小数 DPI 下零模糊水平外阴影（`blur = 0`）：
    //    元素位于 [11, 51]×[11, 51]（物理 [16.5, 76.5]×[16.5, 76.5]），阴影向右偏移 10px（物理 [31.5, 91.5]×[16.5, 76.5]）。
    //    - 共享顶边 (50, 16)：阴影在 cutout 内部全被挖空，精确面积差为 0，必须严格为纯白（绝不能出现 ~64 LSB 幻影灰边）！
    //    - 共享右上角 (76, 16)：阴影覆盖右半×下半 0.5×0.5 = 0.25，cutout 覆盖左半×下半 0.25 且互不相交，
    //      精确面积差为 0.25 -> BGRA 约 191（独立乘积会错算为 0.375 -> 159）。
    let mut app_sharp = Runtime::new();
    app_sharp
        .mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 100px; height: 100px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="card"
                        style="position: absolute; left: 11px; top: 11px; width: 40px; height: 40px; background-color: transparent; box-shadow: 10px 0px 0px 0px #000000"
                    />
                </view>
            }
        })
        .expect("mount sharp shadow");
    let snap_sharp = app_sharp.presentation().expect("snap_sharp");
    let sc_sharp = scene(&snap_sharp, 100.0, 100.0, 1.5);
    let px_sharp = render(
        &context,
        &sc_sharp,
        wgpu::TextureFormat::Bgra8Unorm,
        150,
        150,
    );

    let shared_top = px_sharp.at(50, 16);
    assert_eq!(
        shared_top,
        [255, 255, 255, 255],
        "1.5x DPI sharp shadow along shared cutout edge must have zero phantom fringe, got {shared_top:?}"
    );
    let shared_corner = px_sharp.at(76, 16);
    // Exact coverage 0.25 over white => 255 * 0.75 = 191.25 (±2 LSB for GPU rounding).
    assert!(
        (shared_corner[0] as i32 - 191).abs() <= 2
            && (shared_corner[1] as i32 - 191).abs() <= 2
            && (shared_corner[2] as i32 - 191).abs() <= 2,
        "1.5x DPI sharp shadow at shared corner (76, 16) must match exact 0.25 coverage (~191), got {shared_corner:?}"
    );

    // 2. 1.0x DPI 圆角锐利外阴影：完全被 cutout 包裹的子区间（negative spread `-1px` + `dx=1px`）
    //    在圆角弧交叠处绝不能渗出灰边。
    let render_sdf = |sc: &Scene, w: u16, h: u16| -> (Pixels, (u32, u32)) {
        let mut renderer = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, w, h).expect("cfg"),
        );
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(sc, &mut paint, &mut persistent, &mut encoder)
            .expect("render sdf");
        context.queue().submit([encoder.finish()]);
        persistent.commit_submitted(1, !stats.partial_encode());
        paint.commit();
        let counts = renderer.last_sdf_instance_counts();
        let pixels = Pixels::read(
            &context,
            persistent.texture().expect("persistent tex"),
            w,
            h,
        );
        (pixels, counts)
    };

    let mut app_contained = Runtime::new();
    app_contained
        .mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 160px; height: 120px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="box"
                        style="position: absolute; left: 20px; top: 20px; width: 100px; height: 60px; border-radius: 20px; background-color: transparent; box-shadow: 1px 0px 0px -1px #000000"
                    />
                </view>
            }
        })
        .expect("mount contained sharp shadow");
    let snap_c = app_contained.presentation().expect("snap_c");
    let sc_c = scene(&snap_c, 160.0, 120.0, 1.0);
    let (px_c, c_counts) = render_sdf(&sc_c, 160, 120);
    assert!(
        c_counts.1 >= 1,
        "contained sharp shadow must run on SDF pipeline"
    );
    // shadow=[22,21,120,79] r=19 完全包含于 cutout=[20,20,120,80] r=20：全画布任意像素必须为纯白！
    for y in 18..85 {
        for x in 18..125 {
            assert_eq!(
                px_c.at(x, y),
                [255, 255, 255, 255],
                "sharp shadow strictly inside cutout must never leak at ({x}, {y})"
            );
        }
    }

    // 3. 大半径 1px 锐利环（`r = 100, spread = 1px`）、交错圆弧（`r = 100, ox = 16 / 20`）
    //    与中等半径单 cutout 圆弧（`r = 40, ox = 10`）：验证曲边路径解析 Y 切分与圆圆交点精度 <= 2 LSB。
    {
        let mut app_ring = Runtime::new();
        app_ring
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 280px; height: 240px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="ring"
                            style="position: absolute; left: 20px; top: 20px; width: 240px; height: 200px; border-radius: 100px; background-color: transparent; box-shadow: 0px 0px 0px 1px #000000"
                        />
                    </view>
                }
            })
            .expect("mount r100 1px ring");
        let sc_ring = scene(&app_ring.presentation().expect("snap"), 280.0, 240.0, 1.0);
        let (px_ring, counts) = render_sdf(&sc_ring, 280, 240);
        assert!(counts.1 >= 1, "r100 1px ring must execute on SDF pipeline");
        // 解析精确覆盖率 0.282067 -> 255 * (1 - 0.282067) = 183.07。
        let p = px_ring.at(112, 20);
        assert!(
            (p[0] as i32 - 183).abs() <= 2 && (p[2] as i32 - 183).abs() <= 2,
            "r=100 1px ring at (112, 20) must match exact ~183, got {p:?}"
        );
    }
    {
        let mut app_cross = Runtime::new();
        app_cross
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 260px; height: 240px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="cross16"
                            style="position: absolute; left: 10px; top: 10px; width: 200px; height: 200px; border-radius: 100px; background-color: transparent; box-shadow: 16px 0px 0px 0px #000000"
                        />
                    </view>
                }
            })
            .expect("mount r100 ox=16");
        let sc_c16 = scene(&app_cross.presentation().expect("snap"), 260.0, 240.0, 1.0);
        let (px_c16, counts) = render_sdf(&sc_c16, 260, 240);
        assert!(counts.1 >= 1, "r100 ox=16 must execute on SDF pipeline");
        // 解析精确覆盖率 0.080259 -> 255 * (1 - 0.080259) = 234.53。
        let p16 = px_c16.at(118, 10);
        assert!(
            (p16[0] as i32 - 235).abs() <= 2 && (p16[2] as i32 - 235).abs() <= 2,
            "r=100 ox=16 crossing arcs at (118, 10) must match exact ~235, got {p16:?}"
        );

        let mut app_cross20 = Runtime::new();
        app_cross20
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 260px; height: 240px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="cross20"
                            style="position: absolute; left: 10px; top: 10px; width: 200px; height: 200px; border-radius: 100px; background-color: transparent; box-shadow: 20px 0px 0px 0px #000000"
                        />
                    </view>
                }
            })
            .expect("mount r100 ox=20");
        let sc_c20 = scene(
            &app_cross20.presentation().expect("snap"),
            260.0,
            240.0,
            1.0,
        );
        let (px_c20, counts20) = render_sdf(&sc_c20, 260, 240);
        assert!(counts20.1 >= 1, "r100 ox=20 must execute on SDF pipeline");
        // 解析精确覆盖率 0.100506 -> 255 * (1 - 0.100506) = 229.37（未切分 GL4 会完全丢像素得 255）。
        let p20 = px_c20.at(120, 10);
        assert!(
            (p20[0] as i32 - 229).abs() <= 2 && (p20[2] as i32 - 229).abs() <= 2,
            "r=100 ox=20 crossing arcs at (120, 10) must match exact ~229 without dropout, got {p20:?}"
        );
    }
    {
        let mut app_r40 = Runtime::new();
        app_r40
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 180px; height: 140px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="r40"
                            style="position: absolute; left: 20px; top: 20px; width: 120px; height: 80px; border-radius: 40px; background-color: transparent; box-shadow: 10px 0px 0px 0px #000000"
                        />
                    </view>
                }
            })
            .expect("mount r40 ox=10");
        let sc_r40 = scene(&app_r40.presentation().expect("snap"), 180.0, 140.0, 1.0);
        let (px_r40, counts) = render_sdf(&sc_r40, 180, 140);
        assert!(counts.1 >= 1, "r40 ox=10 must execute on SDF pipeline");
        // 解析精确覆盖率 0.254993 -> 255 * (1 - 0.254993) = 189.98。
        let p40 = px_r40.at(104, 20);
        assert!(
            (p40[0] as i32 - 190).abs() <= 2 && (p40[2] as i32 - 190).abs() <= 2,
            "r=40 ox=10 single cutout arc at (104, 20) must match exact ~190, got {p40:?}"
        );
    }

    // 4. 大半径半拱（`r = 100`）、对角叶形（`100px 0px 100px 0px`）与 5×5 小圆点（多角共存像素）：
    //    外角圆判据与通用多角解析 Y 切分保证所有像素误差 <= 2 LSB。
    let mut app_arch = Runtime::new();
    app_arch
        .mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 240px; height: 140px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="arch"
                        style="position: absolute; left: 10px; top: 10px; width: 200px; height: 100px; border-radius: 100px 100px 0px 0px; background-color: #0044ff"
                    />
                </view>
            }
        })
        .expect("mount large arch");
    let snap_a = app_arch.presentation().expect("snap_a");
    let sc_a = scene(&snap_a, 240.0, 140.0, 1.0);
    let (px_a, arch_counts) = render_sdf(&sc_a, 240, 140);
    assert!(
        arch_counts.0 >= 2,
        "large arch must execute on SDF pipeline"
    );
    // 像素 (105, 10) 上半左圆弧解析覆盖率 = 0.898281，蓝色 rgb(0, 68, 255) 叠白底：
    // R = 255*(1-0.898281) ≈ 26, G = 68*0.898281 + 255*0.101719 ≈ 87, B = 255 (BGRA = [255, 87, 26, 255])。
    let tangent_px = px_a.at(105, 10);
    assert!(
        (tangent_px[2] as i32 - 26).abs() <= 2 && (tangent_px[1] as i32 - 87).abs() <= 2,
        "r=100 arch tangential pixel (105, 10) must match analytical coverage ~0.898 (BGRA ~[255,87,26,255]), got {tangent_px:?}"
    );

    let mut app_leaf = Runtime::new();
    app_leaf
        .mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 140px; height: 140px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="leaf"
                        style="position: absolute; left: 10px; top: 10px; width: 100px; height: 100px; border-radius: 100px 0px 100px 0px; background-color: #0044ff"
                    />
                    <view
                        aria:label="dot5"
                        style="position: absolute; left: 120px; top: 20px; width: 5px; height: 5px; border-radius: 2.5px; background-color: #000000"
                    />
                </view>
            }
        })
        .expect("mount leaf and dot");
    let sc_leaf = scene(&app_leaf.presentation().expect("snap"), 140.0, 140.0, 1.0);
    let (px_leaf, leaf_counts) = render_sdf(&sc_leaf, 140, 140);
    assert!(
        leaf_counts.0 >= 3,
        "leaf and 5x5 dot must execute on SDF pipeline"
    );
    // 叶形 (102, 10) 精确覆盖率 0.717933 -> R ≈ 72；(101, 10) 精确覆盖率 0.637674 -> R ≈ 92。
    let leaf_102 = px_leaf.at(102, 10);
    let leaf_101 = px_leaf.at(101, 10);
    assert!(
        (leaf_102[2] as i32 - 72).abs() <= 2,
        "100x100 leaf (102, 10) must match exact R≈72, got {leaf_102:?}"
    );
    assert!(
        (leaf_101[2] as i32 - 92).abs() <= 2,
        "100x100 leaf (101, 10) must match exact R≈92, got {leaf_101:?}"
    );
    // 5×5 小圆点顶点像素 (122, 20) 精确覆盖率 0.983233 -> 255*(1 - 0.983233) ≈ 4（未切分多角路径误得 0）。
    let dot_px = px_leaf.at(122, 20);
    assert!(
        (dot_px[0] as i32 - 4).abs() <= 2,
        "5x5 dot apex pixel (122, 20) must match exact ~4, got {dot_px:?}"
    );
}

#[test]
fn hybrid_sdf_analytical_tiny_circle_huge_radius_and_rotating_spinner_partial_parity() {
    use std::time::Duration;

    let Some(context) = context() else {
        return;
    };

    // 1. 解析闭式圆角边界精度验证：
    //    - 2×2 微圆（r = 1px，单像素含圆角）精确四分圆面积 pi/4 ≈ 0.7854 -> 255*(1 - 0.7854) ≈ 55；
    //    - 1×1 微圆（r = 0.5px，四角共处同一像素 [50..51]×[20..21]）精确总面积 pi/4 ≈ 0.7854 -> ~55；
    //    - r = 50_000 极大圆角（有理化 + 泰勒闭式弓形面积，零 float32 灾难性相消）：
    //      左上角位于 (10, 40)，像素 (100, 40) 距切点 Δx = 90，垂落 y = r - sqrt(r^2 - 90^2) ≈ 0.081，
    //      覆盖率应非常接近 1 - 0.081 = 0.919 -> 255*(1 - 0.919) ≈ 21（若发生 r^2 - x^2 溢出/相消会退化为 0 或 255）。
    let mut app_geo = Runtime::new();
    app_geo
        .mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 240px; height: 140px; background-color: #ffffff; position: relative; overflow: hidden"
                >
                    <view
                        aria:label="dot2"
                        style="position: absolute; left: 20px; top: 20px; width: 2px; height: 2px; border-radius: 1px; background-color: #000000"
                    />
                    <view
                        aria:label="dot1"
                        style="position: absolute; left: 50px; top: 20px; width: 1px; height: 1px; border-radius: 0.5px; background-color: #000000"
                    />
                    <view
                        aria:label="huge-r"
                        style="position: absolute; left: -49890px; top: 40px; width: 100000px; height: 100000px; border-radius: 50000px; background-color: #000000"
                    />
                </view>
            }
        })
        .expect("mount extreme sdf geometry");
    let sc_geo = scene(&app_geo.presentation().expect("snap"), 240.0, 140.0, 1.0);
    let mut r_geo = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 240, 140).expect("cfg"),
    );
    let px_geo = render_into(
        &context,
        &mut r_geo,
        &sc_geo,
        wgpu::TextureFormat::Bgra8Unorm,
        240,
        140,
    );
    assert!(
        r_geo.last_sdf_instance_counts().0 >= 4,
        "extreme radius shapes must render on SDF quad pipeline"
    );
    let p_dot2 = px_geo.at(20, 20);
    assert!(
        (p_dot2[0] as i32 - 55).abs() <= 2,
        "2x2 circle quadrant pixel must match exact pi/4 coverage (~55), got {p_dot2:?}"
    );
    let p_dot1 = px_geo.at(50, 20);
    assert!(
        (p_dot1[0] as i32 - 55).abs() <= 2,
        "1x1 circle single-pixel 4-corner sum must match exact pi/4 coverage (~55), got {p_dot1:?}"
    );
    // 圆心在 x = -49890 + 50000 = 110, y = 40 + 50000 = 50040；
    // 在 x = 200（Δx = 90）处，像素 [200..201] 覆盖 Δx ∈ [90, 91]，弓高 ≈ (90.5^2)/(2*50000) = 0.0819，
    // 覆盖率 ≈ 0.9181 -> 255 * 0.0819 ≈ 21。
    let p_huge = px_geo.at(200, 40);
    assert!(
        (p_huge[0] as i32 - 21).abs() <= 2,
        "r=50000 analytical corner spandrel at (200, 40) must be cancellation-free (~21), got {p_huge:?}"
    );
    // 圆弧顶点正上方 y = 39 必须纯白，顶点内部 y = 41 必须纯黑。
    assert_eq!(px_geo.at(110, 39), [255, 255, 255, 255]);
    assert_eq!(px_geo.at(110, 41), [0, 0, 0, 255]);

    // 2. 旋转 `animate-spin` 图标在 SDF 卡片旁连续旋转并跨越 1000ms 回绕：
    //    验证增量局部规划 + `PersistentTarget` 与冷全帧渲染逐像素一致。
    let mut app_spin = Runtime::new();
    app_spin
        .mount(|| {
            view! {
                <view
                    aria:label="canvas"
                    style="width: 240px; height: 120px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="card-left"
                        style="margin-left: 16px; margin-top: 20px; width: 96px; height: 48px; background-color: #1e293b; border-radius: 10px; border: 1px solid #334155; padding: 16px 12px"
                    >
                        <icon
                            name="loader-2"
                            class="animate-spin"
                            style="width: 16px; height: 16px; color: #f8fafc"
                        />
                    </view>
                    <view
                        aria:label="card-right"
                        style="position: absolute; left: 128px; top: 20px; width: 96px; height: 48px; background-color: #2563eb; border-radius: 10px"
                    />
                </view>
            }
        })
        .expect("mount spinner scene");

    let viewport = Viewport::new(240.0, 120.0, 1.0).expect("vp");
    let mut sc_cache = SceneCache::new();
    let env = test_env();
    let paths = InteractionPaths::default();
    let snap = app_spin.presentation().expect("snap");
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 240, 120).expect("cfg"),
    );
    let mut paint = PaintCache::new();
    let mut persistent = PersistentTarget::new();

    // Frame 0 (`t=0`) 与 Frame 1 (`t=120ms`, `transform: none -> rotate`) 建立持久目标与叶变换树。
    let s0 = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache).expect("s0");
    {
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&s0, &mut paint, &mut persistent, &mut encoder)
            .expect("frame 0");
        context.queue().submit([encoder.finish()]);
        persistent.commit_submitted(1, !stats.partial_encode());
        paint.commit();
    }
    sc_cache.advance(Duration::from_millis(120));
    let s1 = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache).expect("s1");
    {
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&s1, &mut paint, &mut persistent, &mut encoder)
            .expect("frame 1");
        context.queue().submit([encoder.finish()]);
        persistent.commit_submitted(2, !stats.partial_encode());
        paint.commit();
    }

    // 推进多帧（含跨越 1000ms 周期 `960ms -> 1020ms` 回绕），每帧均走 Tier-1C + partial_encode 且与冷全帧零像素差分。
    for (frame_idx, step_ms) in [240_u64, 240, 360, 60, 120].into_iter().enumerate() {
        sc_cache.advance(Duration::from_millis(step_ms));
        let sc = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache).expect("sc");
        assert!(
            sc.is_incremental_patch(),
            "spinner frame {frame_idx} (+{step_ms}ms) must stay on Tier-1C incremental patch"
        );
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&sc, &mut paint, &mut persistent, &mut encoder)
            .expect("spinner partial");
        context.queue().submit([encoder.finish()]);
        persistent.commit_submitted(frame_idx as u64 + 3, !stats.partial_encode());
        paint.commit();
        assert!(
            stats.partial_encode(),
            "spinner frame {frame_idx} (+{step_ms}ms) must take partial encode fast path"
        );
        let partial_px = Pixels::read(
            &context,
            persistent.texture().expect("persistent tex"),
            240,
            120,
        );
        let full_px = render(&context, &sc, wgpu::TextureFormat::Bgra8Unorm, 240, 120);
        assert_eq!(
            partial_px.differing(&full_px),
            Vec::new(),
            "spinner partial encode frame {frame_idx} (+{step_ms}ms) must match cold full render pixel-for-pixel"
        );
    }
}

#[test]
fn stage2_zero_vello_card_badge_dashed_empty_and_spinning_opacity_button_partial_parity() {
    use std::time::Duration;

    let Some(context) = context() else {
        return;
    };

    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 320, 220).expect("cfg"),
    );

    // 1. 空场景（零绘制图元，仅视口清屏）：走纯 Tier-0 SDF 清屏快路径。
    {
        let mut app_empty = Runtime::new();
        app_empty
            .mount(|| {
                view! {
                    <view
                        aria:label="empty-root"
                        style="width: 320px; height: 220px; background-color: transparent"
                    />
                }
            })
            .expect("mount empty scene");
        let sc_empty = scene(&app_empty.presentation().expect("snap"), 320.0, 220.0, 1.0);
        let px_empty = render_into(
            &context,
            &mut renderer,
            &sc_empty,
            wgpu::TextureFormat::Bgra8Unorm,
            320,
            220,
        );
        assert!(
            renderer.last_sparse_strip_count() == 0 && renderer.last_isolation_layer_count() == 0,
            "empty viewport clear must stay pure Tier-0 SDF"
        );
        assert_eq!(px_empty.at(160, 110), BLUE_BGRA);
    }

    // 2. 卡片（圆角 overflow-hidden + 仅底边 border-b 页眉）、徽章胶囊（overflow-hidden rounded-full）、
    //    圆角虚线边框、轮廓焦点环与单色字形图集：整帧 100% 走原生 SDF + R8Unorm 图集，零 Vello 初始化。
    {
        let mut app_ui = Runtime::new();
        app_ui
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 320px; height: 220px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="card"
                            style="position: absolute; left: 12px; top: 12px; width: 180px; height: 110px; background-color: #f8fafc; border-radius: 12px; border: 1px solid #94a3b8; overflow: hidden"
                        >
                            <view
                                aria:label="card-header"
                                style="width: 100%; height: 40px; border-top-left-radius: 12px; border-top-right-radius: 12px; border-bottom: 2px solid #0f172a; padding: 8px 12px"
                            >
                                <text style="color: #0f172a; font-size: 16px">"Card Title"</text>
                            </view>
                            <view
                                aria:label="badge"
                                style="margin-left: 12px; margin-top: 12px; width: 84px; height: 26px; border-radius: 9999px; background-color: #0f172a; overflow: hidden; padding: 4px 10px"
                            >
                                <text style="color: #ffffff; font-size: 12px">"Badge"</text>
                            </view>
                        </view>
                        <view
                            aria:label="dashed-box"
                            style="position: absolute; left: 208px; top: 16px; width: 92px; height: 76px; border-radius: 10px; border: 2px dashed #2563eb; background-color: #eff6ff"
                        />
                        <view
                            aria:label="focus-ring-box"
                            style="position: absolute; left: 20px; top: 146px; width: 100px; height: 40px; border-radius: 8px; background-color: #1e293b; outline: 2px solid #f59e0b; outline-offset: 2px"
                        />
                    </view>
                }
            })
            .expect("mount card/badge/dashed/outline scene");
        let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
        let mut cache = SceneCache::with_text_assets(assets).expect("cache");
        let sc_ui = Scene::build_cached(
            &app_ui.presentation().expect("snap"),
            Viewport::new(320.0, 220.0, 1.0).expect("vp"),
            &test_env(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc_ui");
        let px_ui = render_into(
            &context,
            &mut renderer,
            &sc_ui,
            wgpu::TextureFormat::Bgra8Unorm,
            320,
            220,
        );
        assert!(
            renderer.last_sparse_strip_count() == 0 && renderer.last_isolation_layer_count() == 0,
            "Card + CardHeader(border-b) + Badge + dashed border + outline + monochrome text must stay pure Tier-0 SDF"
        );
        assert!(
            renderer.last_sdf_sprite_count() > 0,
            "monochrome glyphs must rasterize through R8Unorm SDF sprite atlas"
        );
        assert!(
            renderer.last_sdf_instance_counts().0 >= 5,
            "cards, borders, dashed box, and outline must execute on SDF quad pipeline"
        );
        // 核验页眉 2px 底边框可见（card top=12, header height=40 => 底边在 y=50..52）。
        let header_border = px_ui.at(100, 51);
        assert!(
            header_border[0] < 60 && header_border[2] < 40,
            "CardHeader bottom border must render dark slate, got {header_border:?}"
        );
        // 核验虚线盒顶边存在蓝色像素（dashed-box left=208, top=16）。
        let mut blue_dash_pixels = 0usize;
        for x in 220..285 {
            let p = px_ui.at(x, 16);
            if p[0] > 200 && p[2] < 80 {
                blue_dash_pixels += 1;
            }
        }
        assert!(
            (10..60).contains(&blue_dash_pixels),
            "dashed border top edge must alternate blue dashes and gaps, got {blue_dash_pixels} blue pixels"
        );
        // 核验琥珀色外轮廓像素存在（focus-ring-box top=146, offset=2, width=2 => y=142..144）。
        let outline_px = px_ui.at(70, 143);
        assert!(
            outline_px[2] > 220 && outline_px[1] > 140 && outline_px[0] < 40,
            "outline must render amber outside focus-ring-box, got {outline_px:?}"
        );
    }

    // 3. 隔离 `opacity: 0.5` 按钮内旋转 `loader-2` 图标 + 文本：
    //    连续推进多帧（跨越 1000ms 周期回绕）验证：
    //    - 零 Tier-1 稀疏条带与隔离层回退 (`last_sparse_strip_count() == 0`);
    //    - 零 `scratch_texture` 分配 (`!persistent.has_scratch_texture()`);
    //    - 每帧走 Tier-1C + `partial_encode` 且与冷全帧 0-LSB 逐像素一致；
    //    - 图标像素确实在相邻帧发生旋转位移（非空白/静止假阳性）。
    {
        let mut app_op = Runtime::new();
        app_op
            .mount(|| {
                view! {
                    <view
                        aria:label="canvas"
                        style="width: 320px; height: 220px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="pending-button"
                            style="margin-left: 24px; margin-top: 24px; width: 136px; height: 36px; border-radius: 8px; background-color: #0f172a; opacity: 0.5; display: flex; flex-direction: row; align-items: center; gap: 8px; padding: 0px 12px"
                        >
                            <icon
                                name="loader-2"
                                class="animate-spin"
                                style="width: 16px; height: 16px; color: #ffffff"
                            />
                            <text style="color: #ffffff; font-size: 14px">"Saving..."</text>
                        </view>
                        <view
                            aria:label="neighbor-card"
                            style="position: absolute; left: 184px; top: 24px; width: 112px; height: 64px; border-radius: 10px; background-color: #2563eb"
                        />
                    </view>
                }
            })
            .expect("mount opacity spinner button");
        let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
        let mut sc_cache = SceneCache::with_text_assets(assets).expect("cache");
        let viewport = Viewport::new(320.0, 220.0, 1.0).expect("vp");
        let env = test_env();
        let paths = InteractionPaths::default();
        let snap = app_op.presentation().expect("snap");
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();

        // Frame 0 & Frame 1 建立持久目标与旋转叶变换基线。
        let s0 = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache).expect("s0");
        {
            let mut encoder = context.device().create_command_encoder(&Default::default());
            let stats = renderer
                .render_prepared_persistent(&s0, &mut paint, &mut persistent, &mut encoder)
                .expect("opacity frame 0");
            context.queue().submit([encoder.finish()]);
            persistent.commit_submitted(1, !stats.partial_encode());
            paint.commit();
        }
        sc_cache.advance(Duration::from_millis(120));
        let s1 = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache).expect("s1");
        {
            let mut encoder = context.device().create_command_encoder(&Default::default());
            let stats = renderer
                .render_prepared_persistent(&s1, &mut paint, &mut persistent, &mut encoder)
                .expect("opacity frame 1");
            context.queue().submit([encoder.finish()]);
            persistent.commit_submitted(2, !stats.partial_encode());
            paint.commit();
        }
        let mut prev_partial_px = Pixels::read(
            &context,
            persistent.texture().expect("persistent tex"),
            320,
            220,
        );
        let mut saw_frame_pixel_motion = false;

        for (frame_idx, step_ms) in [180_u64, 220, 300, 150, 210].into_iter().enumerate() {
            sc_cache.advance(Duration::from_millis(step_ms));
            let sc = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache).expect("sc");
            assert!(
                sc.is_incremental_patch(),
                "opacity spinner frame {frame_idx} (+{step_ms}ms) must stay on Tier-1C"
            );
            let mut encoder = context.device().create_command_encoder(&Default::default());
            let stats = renderer
                .render_prepared_persistent(&sc, &mut paint, &mut persistent, &mut encoder)
                .expect("opacity spinner partial");
            context.queue().submit([encoder.finish()]);
            persistent.commit_submitted(frame_idx as u64 + 3, !stats.partial_encode());
            paint.commit();

            assert!(
                stats.partial_encode(),
                "opacity spinner frame {frame_idx} (+{step_ms}ms) must take partial encode fast path"
            );
            assert!(
                renderer.last_sparse_strip_count() == 0
                    && renderer.last_isolation_layer_count() == 0,
                "opacity spinner frame {frame_idx} must remain pure Tier-0 SDF"
            );
            assert!(
                !persistent.has_scratch_texture(),
                "pure-SDF partial present must never allocate persistent scratch_texture"
            );

            let partial_px = Pixels::read(
                &context,
                persistent.texture().expect("persistent tex"),
                320,
                220,
            );
            let full_px = render(&context, &sc, wgpu::TextureFormat::Bgra8Unorm, 320, 220);
            assert_eq!(
                partial_px.differing(&full_px),
                Vec::new(),
                "opacity spinner partial frame {frame_idx} (+{step_ms}ms) must match cold full render pixel-for-pixel"
            );
            if !partial_px.differing(&prev_partial_px).is_empty() {
                saw_frame_pixel_motion = true;
            }
            prev_partial_px = partial_px;
        }
        assert!(
            saw_frame_pixel_motion,
            "spinning icon inside opacity group must visibly rotate across animation frames"
        );
    }

    // 4. 在同一 `GpuRenderer` 实例上渲染含 CSS `filter: blur(2px)` 的场景：
    //    验证单提交 Render-Graph v3 与原生矢量引擎产出有效模糊像素。
    {
        let mut app_blur = Runtime::new();
        app_blur
            .mount(|| {
                view! {
                    <view
                        aria:label="blur-root"
                        style="width: 320px; height: 220px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="blurred"
                            style="position: absolute; left: 40px; top: 40px; width: 60px; height: 60px; background-color: #000000; filter: blur(2px)"
                        />
                    </view>
                }
            })
            .expect("mount blur fallback");
        let sc_blur = scene(&app_blur.presentation().expect("snap"), 320.0, 220.0, 1.0);
        let px_blur = render_into(
            &context,
            &mut renderer,
            &sc_blur,
            wgpu::TextureFormat::Bgra8Unorm,
            320,
            220,
        );
        assert!(
            renderer.last_sparse_strip_count() > 0,
            "CSS filter: blur must execute natively through Render-Graph v3 SparseStrips"
        );
        // 模糊外扩到边界外 1px (39, 70) 必须呈现非纯白非纯黑的灰阶抗锯齿过渡。
        let fringe = px_blur.at(39, 70);
        assert!(
            fringe[0] > 20 && fringe[0] < 245,
            "lazy vello fallback must render real blurred fringe at (39, 70), got {fringe:?}"
        );
    }
}

#[test]
fn stage2_r1_regressions_idle_opacity_reclaim_tier1b_sharp_dash_narrow_border_and_access_key() {
    use std::time::Duration;

    let Some(context) = context() else {
        return;
    };

    // 1. 连续 62 个空脏区空闲帧回收 `SdfOpacityScratch` 后，再触发不透明度组内旋转图标增量局部提交：
    //    绝不能 panic，且与冷全帧 0-LSB 一致。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view
                    aria:label="canvas"
                    style="width: 220px; height: 120px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="op-btn"
                        style="margin-left: 20px; margin-top: 20px; width: 120px; height: 36px; border-radius: 8px; background-color: #0f172a; opacity: 0.5; display: flex; flex-direction: row; align-items: center; padding: 0px 10px"
                    >
                        <icon
                            name="loader-2"
                            class="animate-spin"
                            style="width: 16px; height: 16px; color: #ffffff"
                        />
                    </view>
                </view>
            }
        })
        .expect("mount idle reclaim scene");
        let viewport = Viewport::new(220.0, 120.0, 1.0).expect("vp");
        let mut sc_cache = SceneCache::new();
        let env = test_env();
        let paths = InteractionPaths::default();
        let snap = app.presentation().expect("snap");
        let mut renderer = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 220, 120).expect("cfg"),
        );
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();

        let s0 = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache).expect("s0");
        {
            let mut enc = context.device().create_command_encoder(&Default::default());
            let st = renderer
                .render_prepared_persistent(&s0, &mut paint, &mut persistent, &mut enc)
                .expect("s0");
            context.queue().submit([enc.finish()]);
            persistent.commit_submitted(1, !st.partial_encode());
            paint.commit();
        }
        sc_cache.advance(Duration::from_millis(120));
        let s1 = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache).expect("s1");
        {
            let mut enc = context.device().create_command_encoder(&Default::default());
            let st = renderer
                .render_prepared_persistent(&s1, &mut paint, &mut persistent, &mut enc)
                .expect("s1");
            context.queue().submit([enc.finish()]);
            persistent.commit_submitted(2, !st.partial_encode());
            paint.commit();
        }
        // 连续 62 次同帧提交（空脏区）触发 `SdfOpacityScratch::note_idle_frame()` 回收。
        for i in 0..62_u64 {
            let mut enc = context.device().create_command_encoder(&Default::default());
            let st = renderer
                .render_prepared_persistent(&s1, &mut paint, &mut persistent, &mut enc)
                .expect("idle frame");
            context.queue().submit([enc.finish()]);
            persistent.commit_submitted(3 + i, !st.partial_encode());
            paint.commit();
        }
        // 第 63 帧推进动画走增量局部路径：必须无缝重建离屏不透明度纹理且 0-LSB 等价。
        sc_cache.advance(Duration::from_millis(180));
        let s2 = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache).expect("s2");
        assert!(s2.is_incremental_patch());
        {
            let mut enc = context.device().create_command_encoder(&Default::default());
            let st = renderer
                .render_prepared_persistent(&s2, &mut paint, &mut persistent, &mut enc)
                .expect("post-reclaim partial");
            context.queue().submit([enc.finish()]);
            persistent.commit_submitted(100, !st.partial_encode());
            paint.commit();
            assert!(st.partial_encode());
            assert_eq!(renderer.last_sparse_strip_count(), 0);
        }
        let partial_px = Pixels::read(
            &context,
            persistent.texture().expect("persistent tex"),
            220,
            120,
        );
        let full_px = render(&context, &s2, wgpu::TextureFormat::Bgra8Unorm, 220, 120);
        assert_eq!(
            partial_px.differing(&full_px),
            Vec::new(),
            "post-idle-reclaim incremental opacity group must match cold full render pixel-for-pixel"
        );
    }

    // 2. 尖角 4px 虚线盒（`104×104, border: 4px dashed 蓝色, border-radius: 0`）：
    //    右上角紧邻右边缘首段实线像素 `(100, 2)` 必须为纯蓝（绝不因 Voronoi 选错顶边间断而丢像素）。
    {
        let mut app_dash = Runtime::new();
        app_dash
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 120px; height: 120px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="sharp-dash"
                            style="position: absolute; left: 0px; top: 0px; width: 104px; height: 104px; border: 4px dashed #2563eb; background-color: transparent"
                        />
                    </view>
                }
            })
            .expect("mount sharp dash 104");
        let sc = scene(&app_dash.presentation().expect("snap"), 120.0, 120.0, 1.0);
        let mut r = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 120, 120).expect("cfg"),
        );
        let px = render_into(
            &context,
            &mut r,
            &sc,
            wgpu::TextureFormat::Bgra8Unorm,
            120,
            120,
        );
        assert!(
            r.last_sparse_strip_count() == 0 && r.last_isolation_layer_count() == 0,
            "sharp 4px dashed box must stay pure Tier-0 SDF"
        );
        let corner_dash = px.at(100, 2);
        assert!(
            corner_dash[0] > 220 && corner_dash[2] < 60,
            "sharp-corner right-edge dash start (100, 2) must be solid blue, got {corner_dash:?}"
        );
        assert_eq!(
            px.at(100, 1),
            [255, 255, 255, 255],
            "top-edge gap pixel (100, 1) above right butt-cap must remain white"
        );
    }

    // 3. 窄高非等宽圆角盒（`100×12, border-top-left/right-radius: 12px, border-bottom: 2px solid 蓝, bg: 红`）：
    //    着色器通过 `inner_clip` 精确计算 `outer ∩ inner` 并保持 Zero-Vello，
    //    顶角弧像素 `(3, 3)` 保持正确红白抗锯齿（绝不溢出满红或漏出蓝边）。
    {
        let mut app_narrow = Runtime::new();
        app_narrow
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 120px; height: 40px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="narrow-header"
                            style="position: absolute; left: 0px; top: 0px; width: 100px; height: 12px; border-top-left-radius: 12px; border-top-right-radius: 12px; border-bottom: 2px solid #0000ff; background-color: #ff0000"
                        />
                    </view>
                }
            })
            .expect("mount narrow rounded border-b");
        let sc = scene(&app_narrow.presentation().expect("snap"), 120.0, 40.0, 1.0);
        let mut r = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 120, 40).expect("cfg"),
        );
        let px = render_into(
            &context,
            &mut r,
            &sc,
            wgpu::TextureFormat::Bgra8Unorm,
            120,
            40,
        );
        assert!(
            r.last_sparse_strip_count() == 0 && r.last_isolation_layer_count() == 0,
            "narrow rounded-t-xl border-b-2 must stay pure Tier-0 SDF with exact outer ∩ inner SDF"
        );
        // 像素 (3, 3) 位于 r=12 顶左圆角外弧处（覆盖率约 48%，叠白底后 B/G 通道应相等且约 130 而非溢出满红或漏出蓝边）。
        let arc_px = px.at(3, 3);
        assert!(
            arc_px[0] > 80
                && arc_px[1] > 80
                && (i16::from(arc_px[0]) - i16::from(arc_px[1])).abs() <= 2
                && arc_px[2] > 230,
            "narrow rounded-t-xl border-b-2 corner AA at (3, 3) must not clip to opaque red or bleed blue, got {arc_px:?}"
        );
        assert_eq!(
            px.at(0, 0),
            [255, 255, 255, 255],
            "outside top-left rounded corner (0, 0) must stay pure white"
        );
        assert_eq!(
            px.at(50, 11),
            [255, 0, 0, 255],
            "2px solid blue bottom border at (50, 11) must render pure blue"
        );
    }

    // 4. `AccessKey` 下划线必须使用元素解析后的红色 `text_rgba`（而非默认黑色 `palette.text`）。
    {
        let mut app_ak = Runtime::new();
        app_ak
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 160px; height: 60px; background-color: #ffffff; padding: 12px"
                    >
                        <button
                            aria:label="Save"
                            access-key="S"
                            style="color: #ff0000; font-size: 16px; background-color: transparent"
                        >
                            "Save"
                        </button>
                    </view>
                }
            })
            .expect("mount access-key red");
        let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
        let mut cache = SceneCache::with_text_assets(assets).expect("cache");
        let env = test_env().with_access_keys_visible(true);
        let sc = Scene::build_cached(
            &app_ak.presentation().expect("snap"),
            Viewport::new(160.0, 60.0, 1.0).expect("vp"),
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc_ak");
        let mut r = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 160, 60).expect("cfg"),
        );
        let px = render_into(
            &context,
            &mut r,
            &sc,
            wgpu::TextureFormat::Bgra8Unorm,
            160,
            60,
        );
        assert!(
            r.last_sparse_strip_count() == 0 && r.last_isolation_layer_count() == 0,
            "colored AccessKey button must stay pure Tier-0 SDF"
        );
        let mut red_pixels = 0usize;
        let mut dark_black_pixels = 0usize;
        for y in 0..60 {
            for x in 0..160 {
                let p = px.at(x, y);
                if p[2] > 200 && p[0] < 80 && p[1] < 80 {
                    red_pixels += 1;
                }
                if p[0] < 40 && p[1] < 40 && p[2] < 40 {
                    dark_black_pixels += 1;
                }
            }
        }
        assert!(
            red_pixels > 10 && dark_black_pixels == 0,
            "AccessKey underline & text must render in resolved red without black palette.text leakage (red={red_pixels}, black={dark_black_pixels})"
        );
    }

    // 5. Tier-1B `opacity` 过渡（`will-change: opacity` 跨 `1.0 -> 0.5` 与不透明度组内 `0.5 -> 0.75`）：
    //    在同 snapshot revision 下经 `InteractionPaths` + `sc_cache.advance` 真实触发 Tier-1B 增量补丁，
    //    增量局部规划不得沿用旧不透明度或跳过不透明度层，须与冷全帧 0-LSB 一致。
    {
        let mut app_t1b = Runtime::new();
        app_t1b
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 160px; height: 80px; background-color: #ffffff; display: flex; flex-direction: row; gap: 16px; padding: 16px"
                    >
                        <icon
                            aria:label="will-op-icon"
                            name="check"
                            class="opacity-100 hover:opacity-50 transition-opacity duration-200"
                            style="width: 24px; height: 24px; color: #000000; will-change: opacity"
                        />
                        <icon
                            aria:label="grp-op-icon"
                            name="check"
                            class="opacity-50 hover:opacity-75 transition-opacity duration-200"
                            style="width: 24px; height: 24px; color: #000000"
                        />
                    </view>
                }
            })
            .expect("mount tier1b icons");
        let viewport = Viewport::new(160.0, 80.0, 1.0).expect("vp");
        let mut sc_cache = SceneCache::new();
        let env = test_env();
        let snap = app_t1b.presentation().expect("snap");
        let will_id = snap.find_label("will-op-icon").expect("will icon").id();
        let grp_id = snap.find_label("grp-op-icon").expect("grp icon").id();
        let mut renderer = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 160, 80).expect("cfg"),
        );
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();

        // 分别测试 (a) `will-change: opacity` 跨 `1.0 -> <1.0` 和 (b) `PureSdfOpacityGroup` `0.5 -> >0.5`。
        for (case_idx, (case_name, target_id)) in [
            ("will-change 1.0->0.5", will_id),
            ("group 0.5->0.75", grp_id),
        ]
        .into_iter()
        .enumerate()
        {
            let gen_base = (case_idx as u64) * 2 + 1;
            let idle_paths = InteractionPaths::new(Vec::new(), Vec::new(), Vec::new(), gen_base);
            let s0 =
                Scene::build_cached(&snap, viewport, &env, &idle_paths, &mut sc_cache).expect("s0");
            {
                let mut enc = context.device().create_command_encoder(&Default::default());
                let st = renderer
                    .render_prepared_persistent(&s0, &mut paint, &mut persistent, &mut enc)
                    .expect("s0");
                context.queue().submit([enc.finish()]);
                persistent.commit_submitted(gen_base * 10 + 1, !st.partial_encode());
                paint.commit();
            }
            let hover_paths =
                InteractionPaths::new(vec![target_id], Vec::new(), Vec::new(), gen_base + 1);
            let s_start = Scene::build_cached(&snap, viewport, &env, &hover_paths, &mut sc_cache)
                .expect("s_start");
            {
                let mut enc = context.device().create_command_encoder(&Default::default());
                let st = renderer
                    .render_prepared_persistent(&s_start, &mut paint, &mut persistent, &mut enc)
                    .expect("s_start");
                context.queue().submit([enc.finish()]);
                persistent.commit_submitted(gen_base * 10 + 2, !st.partial_encode());
                paint.commit();
            }
            sc_cache.advance(Duration::from_millis(100));
            let s_mid = Scene::build_cached(&snap, viewport, &env, &hover_paths, &mut sc_cache)
                .expect("s_mid");
            assert!(
                s_mid.is_incremental_patch(),
                "{case_name}: mid-transition frame must take Tier-1B incremental patch"
            );
            {
                let mut enc = context.device().create_command_encoder(&Default::default());
                let st = renderer
                    .render_prepared_persistent(&s_mid, &mut paint, &mut persistent, &mut enc)
                    .expect("s_mid");
                context.queue().submit([enc.finish()]);
                persistent.commit_submitted(gen_base * 10 + 3, !st.partial_encode());
                paint.commit();
            }
            let partial_px = Pixels::read(
                &context,
                persistent.texture().expect("persistent tex"),
                160,
                80,
            );
            let full_px = render(&context, &s_mid, wgpu::TextureFormat::Bgra8Unorm, 160, 80);
            assert_eq!(
                partial_px.differing(&full_px),
                Vec::new(),
                "{case_name}: Tier-1B opacity transition must match cold full render pixel-for-pixel"
            );
            sc_cache.advance(Duration::from_millis(250));
        }
    }
}

#[test]
fn stage2_r2_dashed_border_and_fractional_dpi_regressions() {
    let Some(context) = context() else {
        return;
    };

    // 1. 圆角虚线右下角弧长顺时针连续性（`100×100, border: 2px dashed 蓝色, border-radius: 10px`）：
    //    右侧直边末端 `(98, 89)` 与右下圆弧起点 `(98, 90)` 同处实线段（相位约 3.6–4.2），绝不可因 `atan2` 反向跳变为空隙。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 120px; height: 120px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="br-arc"
                        style="position: absolute; left: 0px; top: 0px; width: 100px; height: 100px; border: 2px dashed #0000ff; border-radius: 10px; background-color: transparent"
                    />
                </view>
            }
        })
        .expect("mount br-arc");
        let sc = scene(&app.presentation().expect("snap"), 120.0, 120.0, 1.0);
        let mut r = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 120, 120).expect("cfg"),
        );
        let px = render_into(
            &context,
            &mut r,
            &sc,
            wgpu::TextureFormat::Bgra8Unorm,
            120,
            120,
        );
        assert!(
            r.last_sparse_strip_count() == 0 && r.last_isolation_layer_count() == 0,
            "rounded 2px dashed box must stay pure Tier-0 SDF"
        );
        let br_start = px.at(98, 90);
        assert!(
            br_start[0] > 200 && br_start[2] < 80,
            "BR arc start (98, 90) must stay inside continuous blue dash, got {br_start:?}"
        );
    }

    // 2. 奇数直径正圆虚线（`21×21, border: 2px dashed 蓝色, border-radius: 10.5px`）：
    //    顶切点 `(10, 0)` 位于零长直边中线交界，圆角象限闭区间划分确保无 0 覆盖率针孔。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 40px; height: 40px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="odd-circle"
                        style="position: absolute; left: 0px; top: 0px; width: 21px; height: 21px; border: 2px dashed #0000ff; border-radius: 10.5px; background-color: transparent"
                    />
                </view>
            }
        })
        .expect("mount odd-circle");
        let sc = scene(&app.presentation().expect("snap"), 40.0, 40.0, 1.0);
        let mut r = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 40, 40).expect("cfg"),
        );
        let px = render_into(
            &context,
            &mut r,
            &sc,
            wgpu::TextureFormat::Bgra8Unorm,
            40,
            40,
        );
        assert!(
            r.last_sparse_strip_count() == 0 && r.last_isolation_layer_count() == 0,
            "odd-diameter rounded-full dashed circle must stay pure Tier-0 SDF"
        );
        // 顶切点 `(10, 0)` 恰在 `s=0` 实段起缝（左半为间隙 `59.19..59.69`，右半为首段实线 `0..0.5` -> 精确 50% 覆盖）；
        // 左右切点 `(20, 10)`（`s≈14.92`）与 `(0, 10)`（`s≈44.77`）均位于实段中段 -> 满实蓝（均无 0 覆盖针孔）。
        let top_tangent = px.at(10, 0);
        assert!(
            top_tangent[0] > 250
                && (i16::from(top_tangent[1]) - 128).abs() <= 6
                && (i16::from(top_tangent[2]) - 128).abs() <= 6,
            "odd-diameter circle top seam tangent (10, 0) must be exact ~50% blue (no pinhole), got {top_tangent:?}"
        );
        let right_tangent = px.at(20, 10);
        assert!(
            right_tangent[0] > 240 && right_tangent[2] < 20,
            "odd-diameter circle right tangent (20, 10) must be solid blue (no pinhole), got {right_tangent:?}"
        );
        let left_tangent = px.at(0, 10);
        assert!(
            left_tangent[0] > 240 && left_tangent[2] < 20,
            "odd-diameter circle left tangent (0, 10) must be solid blue (no pinhole), got {left_tangent:?}"
        );
    }

    // 3. 1.25x 分数 DPI 尖角虚线内边缘无二次抗锯齿衰减（`100×60, border: 2px dashed 蓝色, bg: 红色`）：
    //    内边界像素 `(5, 2)` 应精确为 50% 蓝 + 50% 红（BGRA ≈ `[128, 0, 128, 255]`），而非 `[64, 0, 191, 255]`。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 120px; height: 80px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="frac-dash"
                        style="position: absolute; left: 0px; top: 0px; width: 100px; height: 60px; border: 2px dashed #0000ff; background-color: #ff0000"
                    />
                </view>
            }
        })
        .expect("mount frac-dash");
        let sc = scene(&app.presentation().expect("snap"), 120.0, 80.0, 1.25);
        let mut r = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 150, 100).expect("cfg"),
        );
        let px = render_into(
            &context,
            &mut r,
            &sc,
            wgpu::TextureFormat::Bgra8Unorm,
            150,
            100,
        );
        assert!(
            r.last_sparse_strip_count() == 0 && r.last_isolation_layer_count() == 0,
            "1.25x DPI sharp dashed box must stay pure Tier-0 SDF"
        );
        let edge_px = px.at(5, 2);
        assert!(
            (i16::from(edge_px[0]) - 128).abs() <= 4
                && edge_px[1] <= 2
                && (i16::from(edge_px[2]) - 128).abs() <= 4,
            "1.25x DPI dashed inner edge (5, 2) must be exact 50/50 blue/red [128, 0, 128], got {edge_px:?}"
        );
    }

    // 4. 1.25x 分数 DPI 圆角虚线切点无 50% 缺口（`96×60, border: 2px dashed 蓝色, border-radius: 6px`）：
    //    物理切点 `(112, 1)` 处于实线中段，必须保持 100% 实蓝（绝不出现半透缺口）。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 120px; height: 80px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="frac-rounded-dash"
                        style="position: absolute; left: 0px; top: 0px; width: 96px; height: 60px; border: 2px dashed #0000ff; border-radius: 6px; background-color: transparent"
                    />
                </view>
            }
        })
        .expect("mount frac-rounded-dash");
        let sc = scene(&app.presentation().expect("snap"), 120.0, 80.0, 1.25);
        let mut r = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 150, 100).expect("cfg"),
        );
        let px = render_into(
            &context,
            &mut r,
            &sc,
            wgpu::TextureFormat::Bgra8Unorm,
            150,
            100,
        );
        assert!(
            r.last_sparse_strip_count() == 0 && r.last_isolation_layer_count() == 0,
            "1.25x DPI rounded dashed box must stay pure Tier-0 SDF"
        );
        let tangent_px = px.at(112, 1);
        assert!(
            tangent_px[0] > 245 && tangent_px[1] < 10 && tangent_px[2] < 10,
            "1.25x DPI rounded dashed tangent (112, 1) must stay solid blue without 50% notch, got {tangent_px:?}"
        );
    }

    // 5. 尖角虚线端帽与斜切验证：
    //    - `78×78, border: 3px dashed 蓝色`：右上角空隙 `(76, 0)` 必须纯白（无幽灵蓝点），右端帽 `(76, 1)` 精确 50% 覆盖；
    //    - `32×32, border: 2.9px dashed 蓝色`（`l_top=29.1, period=14.5, ph=0.10 < 0.5`）：斜切延伸区 `(121, 0)` 必须全实蓝（无变暗欠填充）。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 140px; height: 100px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="butt-78"
                        style="position: absolute; left: 0px; top: 0px; width: 78px; height: 78px; border: 3px dashed #0000ff; background-color: transparent"
                    />
                    <view
                        aria:label="miter-32"
                        style="position: absolute; left: 90px; top: 0px; width: 32px; height: 32px; border: 2.9px dashed #0000ff; background-color: transparent"
                    />
                </view>
            }
        })
        .expect("mount butt-78 and miter-32");
        let sc = scene(&app.presentation().expect("snap"), 140.0, 100.0, 1.0);
        let mut r = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 140, 100).expect("cfg"),
        );
        let px = render_into(
            &context,
            &mut r,
            &sc,
            wgpu::TextureFormat::Bgra8Unorm,
            140,
            100,
        );
        assert!(
            r.last_sparse_strip_count() == 0 && r.last_isolation_layer_count() == 0,
            "sharp 3px dashed butt-cap and miter boxes must stay pure Tier-0 SDF"
        );
        assert_eq!(
            px.at(76, 0),
            [255, 255, 255, 255],
            "78x78 3px dashed empty corner gap (76, 0) must stay pure white without phantom ink"
        );
        let butt_px = px.at(76, 1);
        assert!(
            butt_px[0] > 250
                && (i16::from(butt_px[1]) - 128).abs() <= 6
                && (i16::from(butt_px[2]) - 128).abs() <= 6,
            "78x78 3px dashed right butt-cap (76, 1) must be ~50% blue over white, got {butt_px:?}"
        );
        let miter_px = px.at(121, 0);
        assert!(
            miter_px[0] > 245 && miter_px[1] < 15 && miter_px[2] < 15,
            "32x32 2.9px dashed outer miter (ph=0.10) at (121, 0) must be full solid blue, got {miter_px:?}"
        );
        // 斜切仅填满外侧 `half × half` 方块，绝不可向内侧空隙溢出：
        // TR `(119, 0)` 与 TL `(90, 2)` 必须纯白，`(120, 0)` 精确约 55% 蓝覆盖（BGRA ≈ `[255, 115, 115, 255]`）。
        assert_eq!(
            px.at(119, 0),
            [255, 255, 255, 255],
            "miter-32 inner-adjacent TR gap (119, 0) must stay pure white without miter spill"
        );
        assert_eq!(
            px.at(90, 2),
            [255, 255, 255, 255],
            "miter-32 inner-adjacent TL gap (90, 2) must stay pure white without seam miter spill"
        );
        let tr_edge = px.at(120, 0);
        assert!(
            tr_edge[0] > 250
                && (i16::from(tr_edge[1]) - 115).abs() <= 10
                && (i16::from(tr_edge[2]) - 115).abs() <= 10,
            "miter-32 TR partial dash pixel (120, 0) must be ~55% blue over white, got {tr_edge:?}"
        );
    }

    // 6. 1.25x 分数 DPI 窄高圆角非等宽边框（`100×12, border-top-left/right-radius: 12px, border-bottom: 2px solid 蓝色, bg: 红色`）：
    //    `inner_clip` 精确求交 `outer ∩ inner`，保持 Zero-Vello 且像素 `(0, 12)` 蓝红覆盖与解析面积一致（无 32 LSB 误差）。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view
                    aria:label="root"
                    style="width: 120px; height: 32px; background-color: #ffffff; position: relative"
                >
                    <view
                        aria:label="narrow-125"
                        style="position: absolute; left: 0px; top: 0px; width: 100px; height: 12px; border-top-left-radius: 12px; border-top-right-radius: 12px; border-bottom: 2px solid #0000ff; background-color: #ff0000"
                    />
                </view>
            }
        })
        .expect("mount narrow-125");
        let sc = scene(&app.presentation().expect("snap"), 120.0, 32.0, 1.25);
        let mut r = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 150, 40).expect("cfg"),
        );
        let px = render_into(
            &context,
            &mut r,
            &sc,
            wgpu::TextureFormat::Bgra8Unorm,
            150,
            40,
        );
        assert!(
            r.last_sparse_strip_count() == 0 && r.last_isolation_layer_count() == 0,
            "1.25x DPI narrow rounded-t-xl border-b-2 must stay pure Tier-0 SDF"
        );
        // 像素 `(0, 12)`：白≈0.214、红≈0.372、蓝≈0.414 -> BGRA ≈ `[160, 55, 150, 255]`（旧算法错算出 B≈128, R≈182）。
        let seam_px = px.at(0, 12);
        assert!(
            seam_px[0] >= 148 && seam_px[0] <= 172 && seam_px[2] >= 138 && seam_px[2] <= 162,
            "1.25x DPI narrow rounded border seam (0, 12) must match exact outer ∩ inner area, got {seam_px:?}"
        );
    }

    // 7. 不对称大圆角虚线象限隔离 + 共享虚线外轮廓准入回退 + `r == w` 弧心 `safe_atan2` 零 NaN 校验：
    //    - `100×16` 不对称圆角虚线盒（`16px 16px 0 0` 与 `1.25x` 下 `14px 14px 2px 2px`）底边空隙绝不被顶角弧劫持；
    //    - `7×7, outline: 4px dashed 红色, outline-offset: -4px`（`mid < w`）经共享守卫退回 Vello，中心 `(3, 3)` 为实红；
    //    - `40×40, border: 3px dashed 蓝色, border-radius: 3px`（`1.5x`, `r == w`）弧心像素 `(4, 4)` 保持 Zero-Vello 且无 NaN。
    {
        let mut app_asym = Runtime::new();
        app_asym
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 120px; height: 40px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="asym-t"
                            style="position: absolute; left: 0px; top: 0px; width: 100px; height: 16px; border: 2px dashed #0000ff; border-top-left-radius: 16px; border-top-right-radius: 16px; background-color: transparent"
                        />
                    </view>
                }
            })
            .expect("mount asym-t");
        let sc = scene(&app_asym.presentation().expect("snap"), 120.0, 40.0, 1.0);
        let px = render(&context, &sc, wgpu::TextureFormat::Bgra8Unorm, 120, 40);
        assert_eq!(
            px.at(13, 14),
            [255, 255, 255, 255],
            "100x16 rounded-t-2xl dashed bottom-border gap (13, 14) must not be hijacked by TL arc"
        );

        let mut app_asym_125 = Runtime::new();
        app_asym_125
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 120px; height: 32px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="asym-125"
                            style="position: absolute; left: 0px; top: 0px; width: 100px; height: 16px; border: 2px dashed #0000ff; border-top-left-radius: 14px; border-top-right-radius: 14px; border-bottom-right-radius: 2px; border-bottom-left-radius: 2px; background-color: transparent"
                        />
                    </view>
                }
            })
            .expect("mount asym-125");
        let sc125 = scene(
            &app_asym_125.presentation().expect("snap"),
            120.0,
            32.0,
            1.25,
        );
        let px125 = render(&context, &sc125, wgpu::TextureFormat::Bgra8Unorm, 150, 40);
        assert_eq!(
            px125.at(6, 17),
            [255, 255, 255, 255],
            "1.25x 100x16 asymmetric rounded dashed bottom gap (6, 17) must stay pure white"
        );

        let mut app_out = Runtime::new();
        app_out
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 32px; height: 32px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="tight-outline"
                            style="position: absolute; left: 4px; top: 4px; width: 7px; height: 7px; outline: 4px dashed #ff0000; outline-offset: -4px; background-color: transparent"
                        />
                    </view>
                }
            })
            .expect("mount tight-outline");
        let sc_out = scene(&app_out.presentation().expect("snap"), 32.0, 32.0, 1.0);
        let mut r_out = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 32, 32).expect("cfg"),
        );
        let px_out = render_into(
            &context,
            &mut r_out,
            &sc_out,
            wgpu::TextureFormat::Bgra8Unorm,
            32,
            32,
        );
        assert!(
            r_out.last_sparse_strip_count() > 0,
            "7x7 4px dashed outline with mid < w must bypass SDF dashed quad and execute natively via Tier-1 SparseStrips"
        );
        assert_eq!(
            px_out.at(7, 7),
            [0, 0, 255, 255],
            "7x7 4px dashed outline center (7, 7) must render solid red"
        );

        let mut app_r_eq_w = Runtime::new();
        app_r_eq_w
            .mount(|| {
                view! {
                    <view
                        aria:label="root"
                        style="width: 60px; height: 60px; background-color: #ffffff; position: relative"
                    >
                        <view
                            aria:label="r-eq-w"
                            style="position: absolute; left: 0px; top: 0px; width: 40px; height: 40px; border: 3px dashed #0000ff; border-radius: 3px; background-color: transparent"
                        />
                    </view>
                }
            })
            .expect("mount r-eq-w");
        let sc_rw = scene(&app_r_eq_w.presentation().expect("snap"), 60.0, 60.0, 1.5);
        let mut r_rw = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 90, 90).expect("cfg"),
        );
        let px_rw = render_into(
            &context,
            &mut r_rw,
            &sc_rw,
            wgpu::TextureFormat::Bgra8Unorm,
            90,
            90,
        );
        assert!(
            r_rw.last_sparse_strip_count() == 0 && r_rw.last_isolation_layer_count() == 0,
            "1.5x 40x40 r==w dashed box must stay pure Tier-0 SDF"
        );
        let center_px = px_rw.at(4, 4);
        assert!(
            center_px[0] > 240 && center_px[3] == 255,
            "1.5x r==w arc-center pixel (4, 4) must produce valid blue/white AA without atan2(0,0) NaN, got {center_px:?}"
        );
    }
}
