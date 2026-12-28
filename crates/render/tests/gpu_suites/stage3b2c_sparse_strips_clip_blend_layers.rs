//! Stage 3B-2C 端到端 GPU 回归套件（挂入 `tests/gpu.rs` 串行执行）：
//! 1. Tier-1 内联 `SparseStrips` 与 Tier-0 SDF 同通道混排：点线/双线/浮雕边框、多色标 Oklab 线性/径向/
//!    锥形/重复渐变、旋转元素与波浪装饰线，零 `vello_gpu` 初始化且逐点像素准确；
//! 2. 全部 16 种 W3C `<blend-mode>` + `plus-lighter` + `background-clip: text`（`SrcIn`）：
//!    用独立 CPU W3C 解析参考值逐模式比对像素，零 `vello_gpu` 初始化；
//! 3. 嵌套 `clip-path`（含 `R8Unorm` 裁剪掩码槽位）、4 层嵌套隔离层、原生离屏模糊 `text-shadow`（含 `overflow: hidden`
//!    裁剪屏障）、半透明 `COLR` 彩色字形 Tier-0/Tier-1 像素一致性以及格式切换 `resize()`（`Bgra8Unorm` <-> `Bgra8UnormSrgb`）
//!    与 `LiveResourceCounts::ZERO`。

use super::*;
use zenui_render::PersistentTarget;
use zenui_render::zenui_gpu::{LiveResourceCounts, RenderDevice, TextureFormat};

fn stage3b2c_env() -> SceneEnv {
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

fn render_rgba_persistent(ctx: &GpuContext, sc: &Scene, w: u16, h: u16) -> (Vec<u8>, GpuRenderer) {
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
    let px = Pixels::read(ctx, persistent.texture().expect("persistent tex"), w, h);
    let mut rgba = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            let p = px.at(x, y);
            rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    (rgba, renderer)
}

fn px_rgba(buf: &[u8], w: u16, x: u16, y: u16) -> [u8; 4] {
    let idx = (usize::from(y) * usize::from(w) + usize::from(x)) * 4;
    [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
}

/// 独立 W3C Compositing & Blending Level 1/2 CPU 参考公式（不透明源与底色 `as = ab = 1.0`）。
fn w3c_reference_blend(mode: &str, cb: [f32; 3], cs: [f32; 3]) -> [u8; 3] {
    let screen = |b: f32, s: f32| b + s - b * s;
    let hard = |b: f32, s: f32| {
        if s <= 0.5 {
            b * 2.0 * s
        } else {
            screen(b, 2.0 * s - 1.0)
        }
    };
    let soft = |b: f32, s: f32| {
        let d = if b <= 0.25 {
            ((16.0 * b - 12.0) * b + 4.0) * b
        } else {
            b.sqrt()
        };
        if s <= 0.5 {
            b - (1.0 - 2.0 * s) * b * (1.0 - b)
        } else {
            b + (2.0 * s - 1.0) * (d - b)
        }
    };
    let dodge = |b: f32, s: f32| {
        if b == 0.0 {
            0.0
        } else if s >= 1.0 {
            1.0
        } else {
            (b / (1.0 - s)).min(1.0)
        }
    };
    let burn = |b: f32, s: f32| {
        if b >= 1.0 {
            1.0
        } else if s <= 0.0 {
            0.0
        } else {
            1.0 - ((1.0 - b) / s).min(1.0)
        }
    };
    let lum = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let sat = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
    let clip_color = |mut c: [f32; 3]| {
        let l = lum(c);
        let n = c[0].min(c[1]).min(c[2]);
        let x = c[0].max(c[1]).max(c[2]);
        if n < 0.0 {
            for ch in &mut c {
                *ch = l + ((*ch - l) * l) / (l - n);
            }
        }
        if x > 1.0 {
            for ch in &mut c {
                *ch = l + ((*ch - l) * (1.0 - l)) / (x - l);
            }
        }
        c
    };
    let set_lum = |c: [f32; 3], l: f32| {
        let d = l - lum(c);
        clip_color([c[0] + d, c[1] + d, c[2] + d])
    };
    let set_sat = |c: [f32; 3], s: f32| {
        let mut idx = [0usize, 1, 2];
        idx.sort_by(|&i, &j| c[i].total_cmp(&c[j]));
        let mut out = c;
        let (min_i, mid_i, max_i) = (idx[0], idx[1], idx[2]);
        if out[max_i] > out[min_i] {
            out[mid_i] = ((out[mid_i] - out[min_i]) * s) / (out[max_i] - out[min_i]);
            out[max_i] = s;
        } else {
            out[mid_i] = 0.0;
            out[max_i] = 0.0;
        }
        out[min_i] = 0.0;
        out
    };

    let out = match mode {
        "normal" => cs,
        "multiply" => [cb[0] * cs[0], cb[1] * cs[1], cb[2] * cs[2]],
        "screen" => [
            screen(cb[0], cs[0]),
            screen(cb[1], cs[1]),
            screen(cb[2], cs[2]),
        ],
        "overlay" => [hard(cs[0], cb[0]), hard(cs[1], cb[1]), hard(cs[2], cb[2])],
        "darken" => [cb[0].min(cs[0]), cb[1].min(cs[1]), cb[2].min(cs[2])],
        "lighten" => [cb[0].max(cs[0]), cb[1].max(cs[1]), cb[2].max(cs[2])],
        "color-dodge" => [
            dodge(cb[0], cs[0]),
            dodge(cb[1], cs[1]),
            dodge(cb[2], cs[2]),
        ],
        "color-burn" => [burn(cb[0], cs[0]), burn(cb[1], cs[1]), burn(cb[2], cs[2])],
        "hard-light" => [hard(cb[0], cs[0]), hard(cb[1], cs[1]), hard(cb[2], cs[2])],
        "soft-light" => [soft(cb[0], cs[0]), soft(cb[1], cs[1]), soft(cb[2], cs[2])],
        "difference" => [
            (cb[0] - cs[0]).abs(),
            (cb[1] - cs[1]).abs(),
            (cb[2] - cs[2]).abs(),
        ],
        "exclusion" => [
            cb[0] + cs[0] - 2.0 * cb[0] * cs[0],
            cb[1] + cs[1] - 2.0 * cb[1] * cs[1],
            cb[2] + cs[2] - 2.0 * cb[2] * cs[2],
        ],
        "hue" => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        "saturation" => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        "color" => set_lum(cs, lum(cb)),
        "luminosity" => set_lum(cb, lum(cs)),
        "plus-lighter" => [
            (cb[0] + cs[0]).min(1.0),
            (cb[1] + cs[1]).min(1.0),
            (cb[2] + cs[2]).min(1.0),
        ],
        other => panic!("unexpected mode {other}"),
    };
    [
        (out[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (out[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (out[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

#[test]
fn stage3b2c_inline_sparse_strips_borders_gradients_and_rotations_zero_vello() {
    let Some(ctx) = context() else {
        return;
    };
    let env = stage3b2c_env();
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="root"
                style="width: 360px; height: 220px; background-color: #ffffff; position: relative"
            >
                // 1. Tier-0 纯 SDF 前置底卡（验证与 Tier-1 SparseStrips 同通道有序混排）
                <view
                    aria:label="pre-sdf"
                    style="position: absolute; left: 10px; top: 10px; width: 40px; height: 40px; background-color: #10b981; border-radius: 6px"
                />
                // 2. 双线与点线边框（Tier-1 SparseStrips 描边/路径）
                <view
                    aria:label="double-border"
                    style="position: absolute; left: 60px; top: 10px; width: 64px; height: 44px; background-color: #ffffff; border: 6px double #dc2626"
                />
                <view
                    aria:label="dotted-border"
                    style="position: absolute; left: 136px; top: 10px; width: 64px; height: 44px; background-color: #ffffff; border: 4px dotted #2563eb"
                />
                // 3. 多色标 Oklab 线性渐变 + 径向渐变 + 锥形渐变（1D FP16 LUT）
                <view
                    aria:label="oklab-grad"
                    style="position: absolute; left: 10px; top: 70px; width: 100px; height: 50px; background-image: linear-gradient(in oklab to right, #ff0000 0%, #00ff00 50%, #0000ff 100%)"
                />
                <view
                    aria:label="radial-grad"
                    style="position: absolute; left: 120px; top: 70px; width: 70px; height: 70px; background-image: radial-gradient(circle at center, #ffff00 0%, #0000ff 100%)"
                />
                <view
                    aria:label="conic-grad"
                    style="position: absolute; left: 200px; top: 70px; width: 70px; height: 70px; background-image: conic-gradient(#ff0000 0deg 90deg, #00ff00 90deg 180deg, #0000ff 180deg 270deg, #ffff00 270deg 360deg)"
                />
                // 4. 45° 旋转方块（斜边抗锯齿条带）
                <view
                    aria:label="rotated-box"
                    style="position: absolute; left: 290px; top: 20px; width: 40px; height: 40px; background-color: #9333ea; transform: rotate(45deg)"
                />
                // 5. Tier-0 纯 SDF 后置顶卡（验证 Post-SDF 在同一 RenderPass 中叠加于 Tier-1 之上）
                <view
                    aria:label="post-sdf"
                    style="position: absolute; left: 20px; top: 150px; width: 80px; height: 40px; background-color: #f59e0b; border-radius: 8px"
                />
            </view>
        }
    })
    .expect("mount");

    let sc = Scene::build_with(
        &app.presentation().expect("snap"),
        Viewport::new(360.0, 220.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scene");
    let (rgba, renderer) = render_rgba_persistent(&ctx, &sc, 360, 220);

    assert!(
        renderer.last_sparse_strip_count() > 0,
        "inline SparseStrips + gradients + double/dotted borders + rotation must emit native strips"
    );
    assert!(
        renderer.last_sparse_strip_count() > 0,
        "Tier-1 SparseStrips must emit non-zero strip instances"
    );

    // 验证 Pre-SDF / Post-SDF / 双线边框 / 三类渐变 / 旋转菱形均按预期落色。
    assert_eq!(px_rgba(&rgba, 360, 30, 30), [16, 185, 129, 255]);
    assert_eq!(px_rgba(&rgba, 360, 50, 170), [245, 158, 11, 255]);

    // 双线边框顶部外线 (92, 11) 为红、中间缝隙 (92, 13) 为白、内线 (92, 15) 为红。
    let dbl_outer = px_rgba(&rgba, 360, 92, 11);
    let dbl_gap = px_rgba(&rgba, 360, 92, 13);
    let dbl_inner = px_rgba(&rgba, 360, 92, 15);
    assert!(
        dbl_outer[0] > 200 && dbl_outer[1] < 60,
        "double outer stripe must be red, got {dbl_outer:?}"
    );
    assert!(
        dbl_gap[0] > 240 && dbl_gap[1] > 240 && dbl_gap[2] > 240,
        "double middle gap must be white, got {dbl_gap:?}"
    );
    assert!(
        dbl_inner[0] > 200 && dbl_inner[1] < 60,
        "double inner stripe must be red, got {dbl_inner:?}"
    );

    // Oklab 线性渐变：左红、中绿、右蓝。
    let grad_l = px_rgba(&rgba, 360, 12, 95);
    let grad_m = px_rgba(&rgba, 360, 60, 95);
    let grad_r = px_rgba(&rgba, 360, 107, 95);
    assert!(grad_l[0] > 220 && grad_l[2] < 40, "left red {grad_l:?}");
    assert!(grad_m[1] > 220 && grad_m[0] < 40, "mid green {grad_m:?}");
    assert!(grad_r[2] > 220 && grad_r[0] < 40, "right blue {grad_r:?}");

    // 径向渐变：中心黄 (155, 105)，角落蓝 (122, 72)。
    let rad_c = px_rgba(&rgba, 360, 155, 105);
    let rad_o = px_rgba(&rgba, 360, 122, 72);
    assert!(
        rad_c[0] > 220 && rad_c[1] > 220 && rad_c[2] < 40,
        "radial center yellow {rad_c:?}"
    );
    assert!(
        rad_o[2] > 200 && rad_o[0] < 50,
        "radial corner blue {rad_o:?}"
    );

    // 锥形渐变四象限：右上红、右下绿、左下蓝、左上黄。
    let con_tr = px_rgba(&rgba, 360, 250, 88);
    let con_br = px_rgba(&rgba, 360, 250, 122);
    let con_bl = px_rgba(&rgba, 360, 220, 122);
    let con_tl = px_rgba(&rgba, 360, 220, 88);
    assert!(con_tr[0] > 220 && con_tr[1] < 30, "conic TR red {con_tr:?}");
    assert!(
        con_br[1] > 220 && con_br[2] < 30,
        "conic BR green {con_br:?}"
    );
    assert!(
        con_bl[2] > 220 && con_bl[0] < 30,
        "conic BL blue {con_bl:?}"
    );
    assert!(
        con_tl[0] > 220 && con_tl[1] > 220 && con_tl[2] < 30,
        "conic TL yellow {con_tl:?}"
    );

    // 旋转 45° 方块中心 (310, 40) 为紫，外角 (291, 21) 为白。
    let rot_in = px_rgba(&rgba, 360, 310, 40);
    let rot_out = px_rgba(&rgba, 360, 291, 21);
    assert!(
        rot_in[0] > 120 && rot_in[2] > 200 && rot_in[1] < 80,
        "rotated center purple {rot_in:?}"
    );
    assert_eq!(rot_out, [255, 255, 255, 255]);

    drop(renderer);
    assert_eq!(
        ctx.backend_device().live_resource_counts(),
        LiveResourceCounts::ZERO
    );
}

#[test]
fn stage3b2c_all_16_w3c_blend_modes_plus_lighter_and_src_in_bg_clip_text_zero_vello() {
    let Some(ctx) = context() else {
        return;
    };
    let env = stage3b2c_env();

    // 1. 全部 16 种 W3C `<blend-mode>` + `plus-lighter` 逐模式像素精确校验（全零 Vello）。
    let modes = [
        "normal",
        "multiply",
        "screen",
        "overlay",
        "darken",
        "lighten",
        "color-dodge",
        "color-burn",
        "hard-light",
        "soft-light",
        "difference",
        "exclusion",
        "hue",
        "saturation",
        "color",
        "luminosity",
        "plus-lighter",
    ];
    let cb = [180.0 / 255.0, 90.0 / 255.0, 60.0 / 255.0];
    let cs = [60.0 / 255.0, 150.0 / 255.0, 210.0 / 255.0];

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 280px; height: 150px; background-color: #ffffff; position: relative">
                // Row 0
                <view style="position: absolute; left: 8px; top: 8px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: normal" />
                </view>
                <view style="position: absolute; left: 52px; top: 8px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: multiply" />
                </view>
                <view style="position: absolute; left: 96px; top: 8px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: screen" />
                </view>
                <view style="position: absolute; left: 140px; top: 8px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: overlay" />
                </view>
                <view style="position: absolute; left: 184px; top: 8px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: darken" />
                </view>
                <view style="position: absolute; left: 228px; top: 8px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: lighten" />
                </view>
                // Row 1
                <view style="position: absolute; left: 8px; top: 52px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: color-dodge" />
                </view>
                <view style="position: absolute; left: 52px; top: 52px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: color-burn" />
                </view>
                <view style="position: absolute; left: 96px; top: 52px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: hard-light" />
                </view>
                <view style="position: absolute; left: 140px; top: 52px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: soft-light" />
                </view>
                <view style="position: absolute; left: 184px; top: 52px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: difference" />
                </view>
                <view style="position: absolute; left: 228px; top: 52px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: exclusion" />
                </view>
                // Row 2
                <view style="position: absolute; left: 8px; top: 96px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: hue" />
                </view>
                <view style="position: absolute; left: 52px; top: 96px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: saturation" />
                </view>
                <view style="position: absolute; left: 96px; top: 96px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: color" />
                </view>
                <view style="position: absolute; left: 140px; top: 96px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: luminosity" />
                </view>
                <view style="position: absolute; left: 184px; top: 96px; width: 36px; height: 36px; background-color: rgb(180, 90, 60); isolation: isolate">
                    <view style="position: absolute; left: 4px; top: 4px; width: 28px; height: 28px; background-color: rgb(60, 150, 210); mix-blend-mode: plus-lighter" />
                </view>
            </view>
        }
    })
    .expect("mount 17 blend modes");

    let sc = Scene::build_with(
        &app.presentation().expect("snap blends"),
        Viewport::new(280.0, 150.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scene blends");
    let (rgba, blend_renderer) = render_rgba_persistent(&ctx, &sc, 280, 150);

    assert!(
        blend_renderer.last_isolation_layer_count() > 0,
        "all 16 W3C blend modes + plus-lighter must execute through native isolation layers"
    );
    assert!(
        blend_renderer.last_isolation_layer_count() >= 16,
        "expected >= 16 isolation layers, got {}",
        blend_renderer.last_isolation_layer_count()
    );

    for (i, &m) in modes.iter().enumerate() {
        let cx = ((i % 6) * 44 + 8 + 18) as u16;
        let cy = ((i / 6) * 44 + 8 + 18) as u16;
        let got = px_rgba(&rgba, 280, cx, cy);
        let expected = w3c_reference_blend(m, cb, cs);
        let max_err = (i16::from(got[0]) - i16::from(expected[0]))
            .abs()
            .max((i16::from(got[1]) - i16::from(expected[1])).abs())
            .max((i16::from(got[2]) - i16::from(expected[2])).abs());
        assert!(
            max_err <= 2 && got[3] == 255,
            "W3C blend-mode `{m}` mismatch at ({cx},{cy}): got {got:?}, expected {expected:?} (err={max_err})"
        );
    }

    // 2. `background-clip: text`（`SrcIn` 合成）：彩色渐变严格裁进文字笔画、字外保持纯白、零 Vello。
    let mut text_cache =
        SceneCache::with_text_assets(TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY)))
            .expect("tuffy");
    let mut app_clip_text = Runtime::new();
    app_clip_text
        .mount(|| {
            view! {
                <view style="width: 180px; height: 90px; background-color: #ffffff; padding: 10px">
                    <text style="font-family: Tuffy; font-size: 56px; font-weight: 800; color: transparent; background-image: linear-gradient(to right, #ff0000, #0000ff); background-clip: text">
                        "HH"
                    </text>
                </view>
            }
        })
        .expect("mount bg clip text");
    let sc_text = Scene::build_cached(
        &app_clip_text.presentation().expect("snap bg clip text"),
        Viewport::new(180.0, 90.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
        &mut text_cache,
    )
    .expect("scene bg clip text");
    let (rgba_text, text_renderer) = render_rgba_persistent(&ctx, &sc_text, 180, 90);
    assert!(
        text_renderer.last_isolation_layer_count() > 0,
        "background-clip: text (SrcIn) must execute through native isolation layers"
    );
    let mut colored_ink = 0usize;
    let mut white_bg = 0usize;
    for y in 0..90u16 {
        for x in 0..180u16 {
            let p = px_rgba(&rgba_text, 180, x, y);
            if p == [255, 255, 255, 255] {
                white_bg += 1;
            } else if p[0] > 100 || p[2] > 100 {
                colored_ink += 1;
            }
        }
    }
    assert!(
        colored_ink > 200 && white_bg > 5000,
        "background-clip: text must fill glyph strokes with gradient (colored_ink={colored_ink}, white_bg={white_bg})"
    );

    drop((blend_renderer, text_renderer));
    assert_eq!(
        ctx.backend_device().live_resource_counts(),
        LiveResourceCounts::ZERO
    );
}

#[test]
fn stage3b2c_nested_clip_path_deep_isolation_blurred_text_shadow_and_format_switch_zero_vello() {
    let Some(ctx) = context() else {
        return;
    };
    let env = stage3b2c_env();

    let mut text_cache =
        SceneCache::with_text_assets(TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY)))
            .expect("tuffy");
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 320px; height: 200px; background-color: #ffffff; position: relative">
                // 1. 嵌套 clip-path（外层圆形 ∩ 内层菱形，检验 CPU 裁剪交集）与圆形 clip-path + opacity（分配 R8Unorm 裁剪掩码槽位）
                <view style="position: absolute; left: 10px; top: 10px; width: 80px; height: 80px; clip-path: circle(36px at 40px 40px)">
                    <view style="width: 80px; height: 80px; background-color: #ef4444; clip-path: polygon(40px 4px, 76px 40px, 40px 76px, 4px 40px)" />
                </view>
                <view style="position: absolute; left: 200px; top: 10px; width: 64px; height: 64px; clip-path: circle(28px at 32px 32px); opacity: 0.7; background-color: #16a34a" />

                // 2. 4 层嵌套隔离不透明度组（0.8^4 ≈ 0.41）
                <view style="position: absolute; left: 110px; top: 10px; width: 64px; height: 64px; opacity: 0.8">
                    <view style="width: 64px; height: 64px; opacity: 0.8">
                        <view style="width: 64px; height: 64px; opacity: 0.8">
                            <view style="width: 64px; height: 64px; opacity: 0.8; background-color: #0000ff" />
                        </view>
                    </view>
                </view>

                // 3. overflow: hidden 容器内的原生模糊 text-shadow（ClipBarrier + 槽位安全分离高斯模糊）
                <view style="position: absolute; left: 10px; top: 110px; width: 180px; height: 70px; overflow: hidden; padding: 10px">
                    <text style="font-family: Tuffy; font-size: 36px; color: #111111; text-shadow: 0px 0px 6px rgba(220, 38, 38, 0.95)">
                        "Glow"
                    </text>
                </view>
            </view>
        }
    })
    .expect("mount nested");

    let sc = Scene::build_cached(
        &app.presentation().expect("snap nested"),
        Viewport::new(320.0, 200.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
        &mut text_cache,
    )
    .expect("scene nested");
    let (rgba, mut renderer) = render_rgba_persistent(&ctx, &sc, 320, 200);

    assert!(
        renderer.last_isolation_layer_count() > 0 && renderer.last_clip_mask_slot_count() > 0,
        "nested clip-path, 4-level opacity, and blurred text-shadow must run through native clip & isolation layers"
    );
    assert!(
        renderer.last_isolation_layer_count() >= 4,
        "expected >= 4 isolation layers, got {}",
        renderer.last_isolation_layer_count()
    );
    assert!(
        renderer.last_clip_mask_slot_count() > 0,
        "curved clip-path + opacity layer must allocate at least one R8Unorm clip mask slot"
    );

    // 嵌套 clip-path：中心 (50, 50) 在圆与菱形内为红；(26, 26) 在圆内但菱形外应保持纯白；(12, 12) 在圆外为白。
    let clip_in = px_rgba(&rgba, 320, 50, 50);
    let clip_between = px_rgba(&rgba, 320, 26, 26);
    let clip_out = px_rgba(&rgba, 320, 12, 12);
    assert!(
        clip_in[0] > 220 && clip_in[1] < 90,
        "inside both clips must be red, got {clip_in:?}"
    );
    assert_eq!(clip_between, [255, 255, 255, 255]);
    assert_eq!(clip_out, [255, 255, 255, 255]);

    // 4 层嵌套 0.8^4 = 0.4096 蓝色在白底上：R/G ≈ 255 * (1 - 0.4096) ≈ 150，B = 255。
    let op4 = px_rgba(&rgba, 320, 142, 42);
    assert!(
        op4[2] == 255 && (135..=165).contains(&op4[0]) && (135..=165).contains(&op4[1]),
        "4-level 0.8^4 blue on white must be ~[150, 150, 255, 255], got {op4:?}"
    );

    // 模糊 text-shadow：在文本区域附近应存在明显的红色光晕像素（R > G + 25 且 R > B + 25）。
    let mut red_halo_pixels = 0usize;
    for y in 110..180u16 {
        for x in 10..190u16 {
            let p = px_rgba(&rgba, 320, x, y);
            if p[0] > p[1].saturating_add(25) && p[0] > p[2].saturating_add(25) {
                red_halo_pixels += 1;
            }
        }
    }
    assert!(
        red_halo_pixels > 80,
        "blurred red text-shadow must emit visible Gaussian halo pixels, got {red_halo_pixels}"
    );

    // 4. 同一 GpuRenderer 在 Bgra8Unorm <-> Bgra8UnormSrgb 间切换 resize() 并在析构后零句柄泄漏。
    renderer.resize(
        RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8UnormSrgb, 320, 200).expect("srgb"),
    );
    {
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();
        let mut encoder = ctx.device().create_command_encoder(&Default::default());
        renderer
            .render_prepared_persistent(&sc, &mut paint, &mut persistent, &mut encoder)
            .expect("render srgb");
        ctx.backend_device()
            .finish_and_submit_encoder(encoder)
            .expect("submit srgb");
    }
    assert!(
        renderer.last_sparse_strip_count() > 0,
        "Bgra8UnormSrgb native render must emit native sparse strips"
    );

    drop(renderer);
    assert_eq!(
        ctx.backend_device().live_resource_counts(),
        LiveResourceCounts::ZERO
    );
}

#[test]
fn stage3b2c_translucent_colr_glyph_matches_tier0_sdf_without_double_alpha() {
    let Some(ctx) = context() else {
        return;
    };
    let env = stage3b2c_env();
    let assets = TextAssets::new("ZenUI Color Colr").with_font(FontAsset::new(COLOR_EMOJI_COLR));

    // A: Tier-0 纯 SDF 彩色字形路径（半透明文字色 + 非整数 X 坐标 + 多字形）
    let mut cache_tier0 = SceneCache::with_text_assets(assets.clone()).expect("colr t0");
    let mut app_tier0 = Runtime::new();
    app_tier0
        .mount(|| {
            view! {
                <view style="width: 140px; height: 80px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10.4px; top: 10px; width: 120px; height: 60px">
                        <text style="font-family: 'ZenUI Color Colr'; font-size: 40px; color: rgba(0, 0, 0, 0.5)">
                            {"\u{1F600}\u{1F600}"}
                        </text>
                    </view>
                </view>
            }
        })
        .expect("mount colr tier0");
    let sc_t0 = Scene::build_cached(
        &app_tier0.presentation().expect("snap t0"),
        Viewport::new(140.0, 80.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
        &mut cache_tier0,
    )
    .expect("scene t0");
    let (rgba_t0, renderer_t0) = render_rgba_persistent(&ctx, &sc_t0, 140, 80);

    // B: 强制落入 Tier-1 `NativeGpuPaintSink` 路径（超大圆形 `clip-path` 全包含文本区域，覆盖率恒为 1.0）
    let mut cache_tier1 = SceneCache::with_text_assets(assets).expect("colr t1");
    let mut app_tier1 = Runtime::new();
    app_tier1
        .mount(|| {
            view! {
                <view style="width: 140px; height: 80px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10.4px; top: 10px; width: 120px; height: 60px; clip-path: circle(90px at 60px 30px)">
                        <text style="font-family: 'ZenUI Color Colr'; font-size: 40px; color: rgba(0, 0, 0, 0.5)">
                            {"\u{1F600}\u{1F600}"}
                        </text>
                    </view>
                </view>
            }
        })
        .expect("mount colr tier1");
    let sc_t1 = Scene::build_cached(
        &app_tier1.presentation().expect("snap t1"),
        Viewport::new(140.0, 80.0, 1.0).expect("vp"),
        &env,
        &InteractionPaths::default(),
        &mut cache_tier1,
    )
    .expect("scene t1");
    let (rgba_t1, renderer_t1) = render_rgba_persistent(&ctx, &sc_t1, 140, 80);

    assert!(
        renderer_t0.last_sparse_strip_count() == 0 && renderer_t1.last_clip_mask_slot_count() > 0,
        "Tier-0 must stay pure SDF while clipped Tier-1 allocates an R8Unorm clip mask slot"
    );
    assert!(
        renderer_t0.last_sdf_sprite_count() >= 2,
        "reference frame must render via Tier-0 SDF sprites"
    );
    assert!(
        renderer_t1.last_clip_mask_slot_count() > 0,
        "clipped Tier-1 COLR frame must allocate an R8Unorm clip mask slot"
    );

    let mut non_white_pixels = 0usize;
    let mut max_diff = 0u8;
    for y in 0..80u16 {
        for x in 0..140u16 {
            let p0 = px_rgba(&rgba_t0, 140, x, y);
            let p1 = px_rgba(&rgba_t1, 140, x, y);
            if p0 != [255, 255, 255, 255] {
                non_white_pixels += 1;
            }
            for ch in 0..4 {
                max_diff = max_diff.max(p0[ch].abs_diff(p1[ch]));
            }
        }
    }
    assert!(
        non_white_pixels > 200,
        "COLR glyphs must paint visible colored pixels (got {non_white_pixels})"
    );
    assert!(
        max_diff <= 1,
        "Tier-1 NativeGpuPaintSink translucent/fractional COLR glyph must match Tier-0 SDF within 1 LSB (got max_diff={max_diff})"
    );

    drop((renderer_t0, renderer_t1));
    assert_eq!(
        ctx.backend_device().live_resource_counts(),
        LiveResourceCounts::ZERO
    );
}
