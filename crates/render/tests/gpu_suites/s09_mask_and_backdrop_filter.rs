//! S09 真实 GPU 像素回读集成测试（挂入 `tests/gpu.rs` 串行执行）：
//! - `backdrop-filter` 高斯模糊、屏幕边缘 `EdgeMode::Clamp` 无暗边、色彩算子、圆角边框裁剪、
//!   45° 旋转局部空间滤波、外阴影不自渗漏、同波次合批与重叠 glass-over-glass 堆叠；
//! - 精确 W3C Filter Effects 2 Backdrop Root 隔离（`opacity < 1` 阻断外层红底，`<overlay>` /
//!   `transform` / `isolation: isolate` 透传外层背景）与渐进模糊（`backdrop-filter + mask`）；
//! - CSS `mask-*`：`alpha` vs `luminance`、四算子 `add`/`subtract`/`intersect`/`exclude`、
//!   含 `none` 透明黑层、`mask-clip: content-box` vs `no-clip`、`filter -> mask` W3C 合成序、
//!   Tailwind v4 端到端 `backdrop-blur-md` / `mask-t-from-50%` 与 S07 持久目标局部编码像素等价性。

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_presentation::PresentationSnapshot;
use zenui_render::{
    GpuContext, GpuRenderer, InteractionPaths, PaintCache, PersistentTarget, RenderError,
    RenderTargetConfig, Scene, SceneCache, SceneEnv, Viewport, planned_encode_ops_for_target, wgpu,
};

fn gpu_context() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(ctx) => Some(ctx),
        Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
            eprintln!("skipping S09 GPU test: {error}");
            None
        }
        Err(error) => panic!("unexpected GPU context error: {error}"),
    }
}

fn solid_canvas_theme(rgb: [u8; 4]) -> Theme {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color(rgb),
        )
        .expect("set background");
    theme
        .set(TokenId::Color(ColorToken::Surface), TokenValue::Color(rgb))
        .expect("set surface");
    theme
}

struct S09Pixels {
    data: Vec<u8>,
    row: u32,
    width: u32,
    height: u32,
}

impl S09Pixels {
    fn rgba(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(x < self.width && y < self.height, "({x},{y}) out of bounds");
        let i = (y * self.row + x * 4) as usize;
        [
            self.data[i + 2],
            self.data[i + 1],
            self.data[i],
            self.data[i + 3],
        ]
    }
}

fn readback_texture(
    ctx: &GpuContext,
    texture: &wgpu::Texture,
    width: u16,
    height: u16,
) -> S09Pixels {
    let unpadded = u32::from(width) * 4;
    let row =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = ctx.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("s09 readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = ctx.device().create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(u32::from(height)),
            },
        },
        wgpu::Extent3d {
            width: u32::from(width),
            height: u32::from(height),
            depth_or_array_layers: 1,
        },
    );
    ctx.queue().submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |res| res.expect("map readback"));
    ctx.device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("gpu poll");
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .expect("mapped bytes")
        .to_vec();
    buffer.unmap();
    S09Pixels {
        data,
        row,
        width: u32::from(width),
        height: u32::from(height),
    }
}

fn render_snapshot(
    ctx: &GpuContext,
    snap: &PresentationSnapshot,
    theme: Theme,
    width: u16,
    height: u16,
) -> S09Pixels {
    let vp = Viewport::new(f32::from(width), f32::from(height), 1.0).expect("vp");
    let env = SceneEnv::default().with_theme(theme);
    let scene = Scene::build_with(snap, vp, &env, &InteractionPaths::default()).expect("scene");
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let config = RenderTargetConfig::new(format, width, height).expect("target config");
    let mut renderer = GpuRenderer::new(ctx, config);
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("s09 test target"),
        size: wgpu::Extent3d {
            width: u32::from(width),
            height: u32::from(height),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let mut encoder = ctx.device().create_command_encoder(&Default::default());
    renderer
        .render(&scene, &view, &mut encoder)
        .expect("render scene");
    ctx.queue().submit([encoder.finish()]);
    readback_texture(ctx, &texture, width, height)
}

#[test]
fn s09_gpu_backdrop_filter_blur_color_ops_and_edge_clamp() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    #[component]
    fn BackdropBasics() -> MountResult<MountPlan> {
        view! {
            <view style="width: 240px; height: 180px">
                <view style="position: absolute; left: 0px; top: 0px; width: 240px; height: 50px; background: #00ff00" />
                <view style="position: absolute; left: 0px; top: 0px; width: 240px; height: 30px; background: transparent; backdrop-filter: blur(10px)" />

                <view style="position: absolute; left: 0px; top: 60px; width: 60px; height: 60px; background: #ff0000" />
                <view style="position: absolute; left: 60px; top: 60px; width: 60px; height: 60px; background: #0000ff" />
                <view style="position: absolute; left: 20px; top: 70px; width: 80px; height: 40px; background: transparent; backdrop-filter: blur(8px)" />

                <view style="position: absolute; left: 140px; top: 60px; width: 80px; height: 60px; background: #ff0000" />
                <view style="position: absolute; left: 150px; top: 70px; width: 60px; height: 40px; background: transparent; backdrop-filter: invert(100%)" />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <BackdropBasics /> }).expect("mount");
    let snap = rt.presentation().expect("snap");
    let px = render_snapshot(
        &ctx,
        &snap,
        solid_canvas_theme([255, 255, 255, 255]),
        240,
        180,
    );

    // 1. 屏幕最顶行 y=0 经 `blur(10px)` + `EdgeMode::Clamp` 保持纯绿，无暗晕！
    let top_edge = px.rgba(120, 0);
    assert!(
        top_edge[1] >= 250 && top_edge[0] <= 5 && top_edge[2] <= 5,
        "top screen edge blur must clamp without dark halo, got {top_edge:?}"
    );

    // 2. 红蓝分界 x=60 经 `blur(8px)` 混合为显著紫色（红与蓝均 >= 80），而卡外 y=62 保持锐利红/蓝。
    let seam = px.rgba(60, 90);
    assert!(
        seam[0] >= 80 && seam[2] >= 80 && seam[1] <= 10,
        "backdrop blur across red/blue seam must blend into purple, got {seam:?}"
    );
    assert_eq!(px.rgba(58, 62), [255, 0, 0, 255]);
    assert_eq!(px.rgba(62, 62), [0, 0, 255, 255]);

    // 3. `backdrop-filter: invert(100%)` 将红底反相为青色 `(0, 255, 255)`，卡外仍为纯红。
    let inv = px.rgba(180, 90);
    assert!(
        inv[0] <= 5 && inv[1] >= 250 && inv[2] >= 250,
        "invert(100%) over red must yield cyan, got {inv:?}"
    );
    assert_eq!(px.rgba(142, 62), [255, 0, 0, 255]);
}

#[test]
fn s09_gpu_backdrop_rounded_rotated_outer_shadow_and_waves() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    #[component]
    fn GeometryAndWaves() -> MountResult<MountPlan> {
        view! {
            <view style="width: 320px; height: 220px">
                <view style="position: absolute; left: 0px; top: 0px; width: 140px; height: 110px; background: #0000ff" />
                <view style="position: absolute; left: 30px; top: 20px; width: 60px; height: 60px; background: transparent; border-radius: 30px; box-shadow: 0px 0px 0px 12px #ff0000; backdrop-filter: invert(100%)" />

                <view style="position: absolute; left: 160px; top: 0px; width: 140px; height: 110px; background: #ff0000" />
                <view style="position: absolute; left: 200px; top: 25px; width: 60px; height: 60px; background: transparent; transform: rotate(45deg); backdrop-filter: invert(100%)" />

                <view style="position: absolute; left: 10px; top: 120px; width: 120px; height: 80px; background: #ff0000" />
                <view style="position: absolute; left: 20px; top: 130px; width: 100px; height: 60px; background: transparent; backdrop-filter: invert(100%)" />
                <view style="position: absolute; left: 70px; top: 130px; width: 50px; height: 60px; background: transparent; backdrop-filter: invert(100%)" />

                <view style="position: absolute; left: 150px; top: 130px; width: 40px; height: 60px; background: transparent; backdrop-filter: invert(100%)" />
                <view style="position: absolute; left: 210px; top: 130px; width: 80px; height: 60px; background: #00ff00" />
                <view style="position: absolute; left: 220px; top: 140px; width: 60px; height: 40px; background: transparent; backdrop-filter: invert(100%)" />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <GeometryAndWaves /> }).expect("mount");
    let snap = rt.presentation().expect("snap");
    let px = render_snapshot(
        &ctx,
        &snap,
        solid_canvas_theme([255, 255, 255, 255]),
        320,
        220,
    );

    // 1. 圆心 (60, 50) 反相蓝 -> 纯黄 (255, 255, 0)（红色外阴影未渗入自身 backdrop-filter）；
    //    外接正方形角 (32, 22) 被圆角裁掉 -> 位于外阴影环带内，呈纯红 (255, 0, 0)。
    let circle_center = px.rgba(60, 50);
    assert!(
        circle_center[0] >= 250 && circle_center[1] >= 250 && circle_center[2] <= 5,
        "rounded backdrop center must invert blue to yellow without self-shadow bleed, got {circle_center:?}"
    );
    let corner_outside = px.rgba(32, 22);
    assert!(
        corner_outside[0] >= 240 && corner_outside[1] <= 15 && corner_outside[2] <= 15,
        "outside rounded corner must show red outer box-shadow, not backdrop, got {corner_outside:?}"
    );

    // 2. 45° 旋转中心 (230, 55) 反相红 -> 青 (0, 255, 255)；未旋转原四角 (202, 27) 在菱形外 -> 纯红。
    let rot_center = px.rgba(230, 55);
    assert!(
        rot_center[0] <= 5 && rot_center[1] >= 250 && rot_center[2] >= 250,
        "rotated backdrop center must be cyan, got {rot_center:?}"
    );
    let rot_outside_corner = px.rgba(202, 27);
    assert!(
        rot_outside_corner[0] >= 245 && rot_outside_corner[1] <= 10,
        "outside rotated diamond must remain red, got {rot_outside_corner:?}"
    );

    // 3. glass-over-glass：左半单层反相红 -> 青；右半双层反相红 -> 青 -> 红。
    let single_glass = px.rgba(40, 160);
    let double_glass = px.rgba(95, 160);
    assert!(
        single_glass[0] <= 5 && single_glass[1] >= 250 && single_glass[2] >= 250,
        "first glass layer must be cyan, got {single_glass:?}"
    );
    assert!(
        double_glass[0] >= 250 && double_glass[1] <= 5 && double_glass[2] <= 5,
        "second overlapping glass layer must re-invert cyan back to red, got {double_glass:?}"
    );

    // 4. 中间插入绿条 -> 卡 2 反相绿为品红 (255, 0, 255)（绝非反相白底的黑）。
    let card2 = px.rgba(250, 160);
    assert!(
        card2[0] >= 250 && card2[1] <= 5 && card2[2] >= 250,
        "intervening green strip before card 2 must be inverted to magenta, got {card2:?}"
    );
}

#[test]
fn s09_gpu_backdrop_root_isolation_overlay_passthrough_and_progressive_blur() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    #[component]
    fn BackdropRootMatrix() -> MountResult<MountPlan> {
        view! {
            <view style="width: 300px; height: 200px; background: #ff0000">
                <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 80px; background: transparent; opacity: 0.8">
                    <view style="position: absolute; left: 0px; top: 0px; width: 50px; height: 80px; background: #00ff00" />
                    <view style="position: absolute; left: 10px; top: 10px; width: 80px; height: 60px; background: transparent; backdrop-filter: invert(100%)" />
                </view>

                <view style="position: absolute; left: 130px; top: 10px; width: 60px; height: 60px; background: transparent; isolation: isolate; transform: translateX(0px)">
                    <view style="width: 60px; height: 60px; background: transparent; backdrop-filter: invert(100%)" />
                </view>

                <view style="position: absolute; left: 210px; top: 10px; width: 70px; height: 100px; background: transparent; backdrop-filter: invert(100%); mask-image: linear-gradient(to bottom, #000 0%, #000 40%, transparent 60%, transparent 100%)" />

                <overlay open={true} frame="window">
                    <view style="position: absolute; left: 130px; top: 110px; width: 60px; height: 60px; background: transparent; backdrop-filter: invert(100%)" />
                </overlay>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <BackdropRootMatrix /> })
        .expect("mount");
    let snap = rt.presentation().expect("snap");
    let px = render_snapshot(&ctx, &snap, solid_canvas_theme([255, 0, 0, 255]), 300, 200);

    // 1a. 嵌套 Backdrop Root 内部绿条上方 (35, 45)：绿反相为品红 (255, 0, 255)，再以 opacity=0.8 合成在红底上 -> R≈255, G≈0, B≈204。
    let nested_over_green = px.rgba(35, 45);
    assert!(
        nested_over_green[0] >= 245 && nested_over_green[1] <= 10 && nested_over_green[2] >= 180,
        "nested backdrop root over inner green must invert green to magenta * 0.8, got {nested_over_green:?}"
    );
    // 1b. 嵌套 Backdrop Root 内部透明空白区 (85, 45)：内部透明 (a=0) 反相后仍透明，透出外部红底 (255, 0, 0)。
    let nested_over_empty = px.rgba(85, 45);
    assert!(
        nested_over_empty[0] >= 245 && nested_over_empty[1] <= 10 && nested_over_empty[2] <= 10,
        "nested backdrop root must block outer red canvas from inverting to cyan, got {nested_over_empty:?}"
    );

    // 2. `isolation: isolate` + `transform` 透传红底 -> 青色 (0, 255, 255)。
    let iso_pass = px.rgba(160, 40);
    assert!(
        iso_pass[0] <= 5 && iso_pass[1] >= 250 && iso_pass[2] >= 250,
        "isolation + transform must pass backdrop through to cyan, got {iso_pass:?}"
    );

    // 3. 渐进蒙版：顶部 (245, 25) 为青色，底部 (245, 95) 为未反相红底。
    let prog_top = px.rgba(245, 25);
    let prog_bot = px.rgba(245, 95);
    assert!(
        prog_top[0] <= 5 && prog_top[1] >= 250 && prog_top[2] >= 250,
        "progressive backdrop+mask top must show inverted cyan, got {prog_top:?}"
    );
    assert!(
        prog_bot[0] >= 250 && prog_bot[1] <= 5 && prog_bot[2] <= 5,
        "progressive backdrop+mask bottom must fade out to uninverted red, got {prog_bot:?}"
    );

    // 4. `<overlay>` 透传页面红底 -> 青色 (0, 255, 255)。
    let overlay_glass = px.rgba(160, 140);
    assert!(
        overlay_glass[0] <= 5 && overlay_glass[1] >= 250 && overlay_glass[2] >= 250,
        "<overlay> must pass backdrop through to cyan, got {overlay_glass:?}"
    );
}

#[test]
fn s09_gpu_mask_modes_composites_clip_boxes_filter_order_and_tailwind() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    #[component]
    fn MaskShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="width: 360px; height: 240px">
                <view style="position: absolute; left: 10px; top: 10px; width: 60px; height: 40px; background: #00ff00; mask-image: linear-gradient(to right, #000 0%, #000 45%, #fff 55%, #fff 100%); mask-mode: alpha" />
                <view style="position: absolute; left: 80px; top: 10px; width: 60px; height: 40px; background: #00ff00; mask-image: linear-gradient(to right, #000 0%, #000 45%, #fff 55%, #fff 100%); mask-mode: luminance" />

                <view style="position: absolute; left: 10px; top: 60px; width: 60px; height: 60px; background: #ff0000; mask-image: linear-gradient(to right, #000 0%, #000 50%, transparent 50%, transparent 100%), linear-gradient(to bottom, #000 0%, #000 50%, transparent 50%, transparent 100%); mask-composite: add" />
                <view style="position: absolute; left: 80px; top: 60px; width: 60px; height: 60px; background: #ff0000; mask-image: linear-gradient(to right, #000 0%, #000 50%, transparent 50%, transparent 100%), linear-gradient(to bottom, #000 0%, #000 50%, transparent 50%, transparent 100%); mask-composite: subtract" />
                <view style="position: absolute; left: 150px; top: 60px; width: 60px; height: 60px; background: #ff0000; mask-image: linear-gradient(to right, #000 0%, #000 50%, transparent 50%, transparent 100%), linear-gradient(to bottom, #000 0%, #000 50%, transparent 50%, transparent 100%); mask-composite: intersect" />
                <view style="position: absolute; left: 220px; top: 60px; width: 60px; height: 60px; background: #ff0000; mask-image: linear-gradient(to right, #000 0%, #000 50%, transparent 50%, transparent 100%), linear-gradient(to bottom, #000 0%, #000 50%, transparent 50%, transparent 100%); mask-composite: exclude" />

                <view style="position: absolute; left: 290px; top: 60px; width: 25px; height: 60px; background: #0000ff; mask-image: linear-gradient(#000, #000), none; mask-composite: intersect" />
                <view style="position: absolute; left: 325px; top: 60px; width: 25px; height: 60px; background: #0000ff; mask-image: linear-gradient(#000, #000), none; mask-composite: add" />

                <view style="position: absolute; left: 10px; top: 140px; width: 60px; height: 60px; padding: 15px; background: #00ff00; mask-image: linear-gradient(#000, #000); mask-clip: content-box" />
                <view style="position: absolute; left: 90px; top: 140px; width: 40px; height: 40px; background: #00ff00; mask-image: linear-gradient(#000, #000); mask-clip: no-clip">
                    <view style="position: absolute; left: 45px; top: 0px; width: 20px; height: 40px; background: #00ff00" />
                </view>

                <view style="position: absolute; left: 180px; top: 140px; width: 60px; height: 40px; filter: drop-shadow(30px 0px 0px #00ff00); mask-image: linear-gradient(to right, #000 0%, #000 45%, transparent 55%, transparent 100%); mask-clip: no-clip">
                    <view style="width: 20px; height: 40px; background: #ff0000" />
                </view>

                <view
                    class="mask-t-from-50%"
                    style="position: absolute; left: 270px; top: 140px; width: 60px; height: 80px; background: #0000ff"
                />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <MaskShowcase /> }).expect("mount");
    let snap = rt.presentation().expect("snap");
    let px = render_snapshot(&ctx, &snap, solid_canvas_theme([0, 0, 0, 255]), 360, 240);

    // 1. `alpha` 左右均全绿；`luminance` 左侧全黑右侧全绿。
    assert!(px.rgba(20, 30)[1] >= 250 && px.rgba(60, 30)[1] >= 250);
    assert!(
        px.rgba(90, 30)[1] <= 5,
        "luminance black half must mask out"
    );
    assert!(
        px.rgba(130, 30)[1] >= 250,
        "luminance white half must stay visible"
    );

    // 2. 四算子四象限验证（TL, TR, BL, BR），阈值 red > 200 表示可见，red < 10 表示隐藏。
    let quads = |ox: u32, oy: u32| -> [bool; 4] {
        [
            px.rgba(ox + 15, oy + 15)[0] > 200, // TL (s=1, d=1)
            px.rgba(ox + 45, oy + 15)[0] > 200, // TR (s=0, d=1)
            px.rgba(ox + 15, oy + 45)[0] > 200, // BL (s=1, d=0)
            px.rgba(ox + 45, oy + 45)[0] > 200, // BR (s=0, d=0)
        ]
    };
    assert_eq!(
        quads(10, 60),
        [true, true, true, false],
        "add = s + d*(1-s)"
    );
    assert_eq!(
        quads(80, 60),
        [false, false, true, false],
        "subtract = s*(1-d)"
    );
    assert_eq!(
        quads(150, 60),
        [true, false, false, false],
        "intersect = s*d"
    );
    assert_eq!(quads(220, 60), [false, true, true, false], "exclude = xor");

    // 3. `none` 层：`intersect` 全黑，`add` 全蓝。
    assert!(
        px.rgba(302, 90)[2] <= 5,
        "intersect with none layer must yield transparent"
    );
    assert!(
        px.rgba(337, 90)[2] >= 250,
        "add with none layer must stay visible"
    );

    // 4. `content-box` 隐藏 padding 区 (15, 145) 保留中心 (40, 170)；`no-clip` 保留溢出子块 (145, 160)。
    assert!(
        px.rgba(15, 145)[1] <= 5,
        "content-box clip must hide padding area"
    );
    assert!(
        px.rgba(40, 170)[1] >= 250,
        "content-box center must stay green"
    );
    assert!(
        px.rgba(145, 160)[1] >= 250,
        "no-clip must preserve overflowing child"
    );

    // 5. `filter` 先于 `mask`：本体的左半 (190, 160) 为红，投射到右半 (220, 160) 的绿阴影被右半透明遮罩裁掉。
    assert!(px.rgba(190, 160)[0] >= 245, "left body stays red");
    assert!(
        px.rgba(220, 160)[1] <= 5,
        "mask must clip post-filter drop-shadow"
    );

    // 6. Tailwind `mask-t-from-50%`：下半 (300, 210) 全蓝，顶边 (300, 142) 显著淡出。
    let tw_top = px.rgba(300, 142);
    let tw_bot = px.rgba(300, 210);
    assert!(
        tw_bot[2] >= 245,
        "Tailwind mask-t-from-50% bottom must stay full blue, got {tw_bot:?}"
    );
    assert!(
        tw_top[2] <= 40,
        "Tailwind mask-t-from-50% top must fade to transparent, got {tw_top:?}"
    );
}

#[test]
fn s09_gpu_persistent_partial_encode_parity_for_mask_and_backdrop() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    #[component]
    fn PersistentS09Scene() -> MountResult<MountPlan> {
        let mask_alt = signal(false);
        let side_alt = signal(false);
        let behind_alt = signal(false);
        css! {
            .b-box {
                position: absolute;
                left: 10px;
                top: 10px;
                width: 60px;
                height: 60px;
                background: #ff0000;
            }
            .b-box[data-alt="true"] {
                background: #00ff00;
            }
            .m-box {
                position: absolute;
                left: 90px;
                top: 10px;
                width: 60px;
                height: 60px;
                background: #ff0000;
                mask-image: linear-gradient(to right, #000 50%, transparent 50%);
            }
            .m-box[data-alt="true"] {
                background: #00ff00;
            }
            .s-box {
                position: absolute;
                left: 170px;
                top: 10px;
                width: 50px;
                height: 50px;
                background: #ff0000;
            }
            .s-box[data-alt="true"] {
                background: #0000ff;
            }
        }
        view! {
            <view style="width: 240px; height: 160px">
                <button
                    aria:label="FlipBehind"
                    style="position: absolute; left: 0px; top: 0px; width: 0px; height: 0px; min-height: 0px; padding: 0px; border: 0px; visibility: hidden"
                    on:click={move || behind_alt.set(!behind_alt.get())}
                />
                <button
                    aria:label="FlipMask"
                    style="position: absolute; left: 0px; top: 0px; width: 0px; height: 0px; min-height: 0px; padding: 0px; border: 0px; visibility: hidden"
                    on:click={move || mask_alt.set(!mask_alt.get())}
                />
                <button
                    aria:label="FlipSide"
                    style="position: absolute; left: 0px; top: 0px; width: 0px; height: 0px; min-height: 0px; padding: 0px; border: 0px; visibility: hidden"
                    on:click={move || side_alt.set(!side_alt.get())}
                />

                <view class="b-box" data:alt={move || behind_alt.get().to_string()} />
                <view style="position: absolute; left: 20px; top: 20px; width: 40px; height: 40px; background: transparent; backdrop-filter: invert(100%)" />

                <view class="m-box" data:alt={move || mask_alt.get().to_string()} />

                <view class="s-box" data:alt={move || side_alt.get().to_string()} />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <PersistentS09Scene /> })
        .expect("mount");

    let (w, h) = (240_u16, 160_u16);
    let vp = Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp");
    let theme = solid_canvas_theme([0, 0, 0, 255]);
    let env = SceneEnv::default().with_theme(theme.clone());
    let mut scene_cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let config = RenderTargetConfig::new(format, w, h).expect("config");
    let mut renderer = GpuRenderer::new(&ctx, config);
    let mut persistent = PersistentTarget::new();

    let render_step = |rt: &mut Runtime,
                       renderer: &mut GpuRenderer,
                       paint: &mut PaintCache,
                       persistent: &mut PersistentTarget,
                       scene_cache: &mut SceneCache| {
        let update = rt.presentation_update().expect("presentation_update");
        let snap = update.snapshot().clone();
        let scene = Scene::build_cached_with_delta(
            &snap,
            update.delta(),
            vp,
            &env,
            &InteractionPaths::default(),
            scene_cache,
        )
        .expect("scene");
        let _ = paint.prepare(&scene);
        let planned = planned_encode_ops_for_target(&scene, paint, persistent, 1.0);
        let mut encoder = ctx.device().create_command_encoder(&Default::default());
        let stats = renderer
            .render_prepared_persistent(&scene, paint, persistent, &mut encoder)
            .expect("persistent render");
        ctx.queue().submit([encoder.finish()]);
        persistent.commit_submitted(scene.build_id(), !stats.partial_encode());
        paint.commit();
        assert_eq!(
            (stats.ops_encoded(), stats.partial_encode()),
            planned,
            "CPU planned_encode_ops_for_target must match GPU stats exactly"
        );
        let full_ref = render_snapshot(&ctx, &snap, theme.clone(), w, h);
        let got = readback_texture(&ctx, persistent.texture().expect("tex"), w, h);
        assert_eq!(
            got.data, full_ref.data,
            "persistent output must match full-frame reference bit-for-bit"
        );
        stats
    };

    // 帧 0：初始全帧
    let _s0 = render_step(
        &mut rt,
        &mut renderer,
        &mut paint,
        &mut persistent,
        &mut scene_cache,
    );

    // 帧 1：仅更新不相交 `Side` -> 局部编码命中 (`partial_encode == true`) 且逐像素等价！
    rt.click_label("FlipSide").expect("flip side");
    let s1 = render_step(
        &mut rt,
        &mut renderer,
        &mut paint,
        &mut persistent,
        &mut scene_cache,
    );
    assert!(
        s1.partial_encode(),
        "disjoint side update must use partial encode"
    );

    // 帧 2：仅更新纯 `mask` 元素颜色 -> `mask` 原生支持局部编码 (`partial_encode == true`) 且逐像素等价！
    rt.click_label("FlipMask").expect("flip mask");
    let s2 = render_step(
        &mut rt,
        &mut renderer,
        &mut paint,
        &mut persistent,
        &mut scene_cache,
    );
    assert!(
        s2.partial_encode(),
        "mask-only update must use partial encode"
    );

    // 帧 3：更新 `backdrop-filter` 后方元素 -> 自动回退完整波次渲染 (`partial_encode == false`) 且反相为品红！
    rt.click_label("FlipBehind").expect("flip behind");
    let s3 = render_step(
        &mut rt,
        &mut renderer,
        &mut paint,
        &mut persistent,
        &mut scene_cache,
    );
    assert!(
        !s3.partial_encode(),
        "backdrop-intersecting update must run full wave render"
    );
    let after = readback_texture(&ctx, persistent.texture().expect("tex"), w, h);
    let glass = after.rgba(40, 40);
    assert!(
        glass[0] >= 250 && glass[1] <= 5 && glass[2] >= 250,
        "updated green behind invert(100%) glass must turn magenta, got {glass:?}"
    );
}

#[test]
fn s09_gpu_isolated_passthrough_blend_filter_outset_and_ancestor_shadow_waves() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    // 1. 非 Backdrop Root 隔离层（`isolation: isolate` 与 `transform: translateX(0px)`）同时包含
    //    `backdrop-filter`（需透传外层黄底 + 前段红底）与更晚绘出的 `mix-blend-mode: multiply`（须只与
    //    隔离层前段红底混合，延伸到外层黄底上方时保持青色 `(0, 255, 255)`，而非与黄底相乘成绿色 `(0, 255, 0)`）。
    #[component]
    fn IsolatedPassthroughScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 260px; height: 120px; background: #ffff00">
                <view style="position: absolute; left: 0px; top: 0px; width: 110px; height: 100px; isolation: isolate; background: #ff0000">
                    <view style="position: absolute; left: 0px; top: 0px; width: 40px; height: 120px; background: transparent; backdrop-filter: invert(100%)" />
                    <view style="position: absolute; left: 50px; top: 0px; width: 40px; height: 120px; background: #00ffff; mix-blend-mode: multiply" />
                </view>
                <view style="position: absolute; left: 130px; top: 0px; width: 110px; height: 100px; transform: translateX(0px); background: #ff0000">
                    <view style="position: absolute; left: 0px; top: 0px; width: 40px; height: 60px; background: transparent; backdrop-filter: invert(100%)" />
                    <view style="position: absolute; left: 50px; top: 0px; width: 40px; height: 120px; background: #00ffff; mix-blend-mode: multiply" />
                </view>
            </view>
        }
    }

    let mut rt1 = Runtime::new();
    rt1.mount(|| view! { <IsolatedPassthroughScene /> })
        .expect("mount");
    let px1 = render_snapshot(
        &ctx,
        &rt1.presentation().expect("snap"),
        solid_canvas_theme([255, 255, 0, 255]),
        260,
        120,
    );
    // 1a. `isolation: isolate`：玻璃内红底上方 -> 青；玻璃延伸至外层黄底 -> 蓝（证明外层背景透传）。
    let iso_glass_in = px1.rgba(20, 50);
    assert!(
        iso_glass_in[0] <= 5 && iso_glass_in[1] >= 250 && iso_glass_in[2] >= 250,
        "backdrop-filter over inner red must be cyan, got {iso_glass_in:?}"
    );
    let iso_glass_out = px1.rgba(20, 110);
    assert!(
        iso_glass_out[0] <= 5 && iso_glass_out[1] <= 5 && iso_glass_out[2] >= 250,
        "backdrop-filter extending over outer yellow must invert to blue, got {iso_glass_out:?}"
    );
    // 1b. `isolation: isolate` 后绘 `multiply(#00ffff)`：红底上方乘为黑 (0,0,0)；延伸到外层黄底上方保持青 (0,255,255)（未隔离则乘为绿 (0,255,0)）。
    let iso_blend_in = px1.rgba(70, 50);
    assert!(
        iso_blend_in[0] <= 5 && iso_blend_in[1] <= 5 && iso_blend_in[2] <= 5,
        "multiply inside isolation after backdrop wave must blend with prior red to black, got {iso_blend_in:?}"
    );
    let iso_blend_out = px1.rgba(70, 110);
    assert!(
        iso_blend_out[0] <= 5 && iso_blend_out[1] >= 250 && iso_blend_out[2] >= 250,
        "multiply outside red box inside isolation must stay cyan instead of blending to green with outer yellow, got {iso_blend_out:?}"
    );
    // 1c. `transform: translateX(0px)` 同样保持跨波次组内混合（红 × 青 = 黑）与外层隔离（黄底上方保持青）。
    let tr_blend_in = px1.rgba(200, 30);
    assert!(
        tr_blend_in[0] <= 5 && tr_blend_in[1] <= 5 && tr_blend_in[2] <= 5,
        "multiply inside transform stacking context after backdrop wave must be black, got {tr_blend_in:?}"
    );
    let tr_blend_out = px1.rgba(200, 110);
    assert!(
        tr_blend_out[0] <= 5 && tr_blend_out[1] >= 250 && tr_blend_out[2] >= 250,
        "multiply outside red box inside transform stacking context must stay cyan, got {tr_blend_out:?}"
    );

    // 2. `backdrop-filter + filter` 可见域反向扩张（视口外 `drop-shadow` 投射入屏 + `blur` 遇 `clip-path` 零黑边）。
    #[component]
    fn BackdropFilterOutsetScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 220px; height: 200px; background: #ff0000">
                <view style="position: absolute; left: -40px; top: 10px; width: 40px; height: 60px; background: transparent; backdrop-filter: invert(100%); filter: drop-shadow(70px 0px 0px #00ff00)" />
                <view style="position: absolute; left: 20px; top: 80px; width: 100px; height: 100px; background: transparent; backdrop-filter: invert(100%); filter: blur(8px); clip-path: inset(0px 0px 0px 50px)" />
            </view>
        }
    }

    let mut rt2 = Runtime::new();
    rt2.mount(|| view! { <BackdropFilterOutsetScene /> })
        .expect("mount");
    let px2 = render_snapshot(
        &ctx,
        &rt2.presentation().expect("snap"),
        solid_canvas_theme([255, 0, 0, 255]),
        220,
        200,
    );
    // 2a. 视口外元素的 `+70px` 绿阴影须完整落在 `(45, 40)`。
    let shadow_px = px2.rgba(45, 40);
    assert!(
        shadow_px[0] <= 5 && shadow_px[1] >= 250 && shadow_px[2] <= 5,
        "offscreen backdrop-filter + drop-shadow must project green shadow into viewport, got {shadow_px:?}"
    );
    // 2b. `clip-path` 左边界 `x=70` 内侧 `x=72` 经 `blur(8px)` 须保持饱满青色（距上下/左右盒边均 ≥ 6σ，零截断暗边）。
    let clip_blur_edge = px2.rgba(72, 130);
    assert!(
        clip_blur_edge[0] <= 5 && clip_blur_edge[1] >= 250 && clip_blur_edge[2] >= 250,
        "backdrop-filter + blur + clip-path must not bleed dark edge inside clip boundary, got {clip_blur_edge:?}"
    );

    // 3. 中间不可见 `filter: drop-shadow` 容器将阴影投射至下游玻璃卡后方：波次规划须追踪祖先 `world_filter_outset` 并拆分波次。
    #[component]
    fn AncestorFilterWaveScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 240px; height: 100px; background: #000000">
                <view style="position: absolute; left: 0px; top: 10px; width: 40px; height: 60px; background: transparent; backdrop-filter: invert(100%)" />
                <view style="position: absolute; left: 50px; top: 10px; width: 30px; height: 60px; visibility: hidden; filter: drop-shadow(100px 0px 0px #00ff00)">
                    <view style="position: relative; z-index: 1; width: 30px; height: 60px; visibility: visible; background: #ff0000" />
                </view>
                <view style="position: absolute; left: 145px; top: 10px; width: 40px; height: 60px; background: transparent; backdrop-filter: invert(100%)" />
            </view>
        }
    }

    let mut rt3 = Runtime::new();
    rt3.mount(|| view! { <AncestorFilterWaveScene /> })
        .expect("mount");
    let px3 = render_snapshot(
        &ctx,
        &rt3.presentation().expect("snap"),
        solid_canvas_theme([0, 0, 0, 255]),
        240,
        100,
    );
    // Card 2 `(165, 40)` 须反相祖先绿阴影为品红 `(255, 0, 255)`，而非误合并进 Wave 0 反相黑底为白。
    let card2_px = px3.rgba(165, 40);
    assert!(
        card2_px[0] >= 250 && card2_px[1] <= 5 && card2_px[2] >= 250,
        "card 2 behind hidden filtered ancestor drop-shadow must invert green to magenta, got {card2_px:?}"
    );
}
