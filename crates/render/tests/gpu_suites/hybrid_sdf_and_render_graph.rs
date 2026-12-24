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
