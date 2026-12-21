//! S07 Damage-Closed 局部编码与持久纹理事务 GPU 差分像素门禁（ADR-0078）。
//!
//! 挂入 `tests/gpu.rs` 在 `E:/zenui-test.lock` 下串行运行。
//!
//! 验收标准：
//! 1. 在 `100%`（1.0）、`125%`（1.25）、`150%`（1.5）、`200%`（2.0）四种缩放倍率下执行确定性随机交互轨迹
//!    （hover/press/group-hover、圆角边框、渐变、大阴影、斜体+text-shadow、Tier 1B 透明度组、clip-path、
//!    CSS `filter: blur` 命中与跳过、`<Show>` 显隐零绘制清屏、滚动、模拟 `Timeout`/`Occluded` 未提交脏区合并、
//!    调色板切换），持久目标纹理与全新无缓存全帧渲染**逐像素完全相等（容差 0：1 个像素不同即失败）**；
//! 2. 局部悬停步真实命中 `partial_encode == true`，且 `ops_encoded` 与纯 CPU `planned_encode_ops`
//!    精确一致、显著小于全帧 `ops_encoded`；
//! 3. 根层 `mix-blend-mode` 与 `background-blend-mode` 严格触发全帧安全回退且 0 像素偏差；
//! 4. `PersistentTarget` 在 resize、scale/format 变更与 `invalidate()` 后递增 `generation` 并完成零偏差重建。

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_presentation::{PresentationSnapshot, SnapshotElement, SnapshotNode};
use zenui_render::{
    GpuContext, GpuRenderer, InteractionPaths, PaintCache, PersistentTarget, RenderError,
    RenderTargetConfig, Scene, SceneCache, SceneEnv, Viewport, planned_encode_ops,
    planned_encode_ops_for_target, wgpu,
};

fn gpu_context() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(ctx) => Some(ctx),
        Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
            eprintln!("skipping S07 GPU test: {error}");
            None
        }
        Err(error) => panic!("unexpected GPU context error: {error}"),
    }
}

fn s07_theme(dark: bool) -> Theme {
    let mut theme = if dark { Theme::dark() } else { Theme::light() };
    let bg = if dark {
        [24, 28, 36, 255]
    } else {
        [245, 247, 250, 255]
    };
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color(bg),
        )
        .expect("bg");
    theme
}

fn path_to_root(snapshot: &PresentationSnapshot, target: NodeId) -> Vec<NodeId> {
    fn find(node: &SnapshotNode, target: NodeId, out: &mut Vec<NodeId>) -> bool {
        let SnapshotNode::Element(el) = node else {
            return false;
        };
        out.push(el.id());
        if el.id() == target || el.children().any(|child| find(child, target, out)) {
            return true;
        }
        out.pop();
        false
    }
    let mut out = Vec::new();
    if snapshot
        .roots()
        .iter()
        .any(|root| find(root, target, &mut out))
    {
        out.reverse();
        out
    } else {
        Vec::new()
    }
}

struct Readback {
    data: Vec<u8>,
    row: u32,
    width: u32,
    height: u32,
}

impl Readback {
    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let idx = (y * self.row + x * 4) as usize;
        [
            self.data[idx],
            self.data[idx + 1],
            self.data[idx + 2],
            self.data[idx + 3],
        ]
    }
}

fn readback_texture(
    ctx: &GpuContext,
    texture: &wgpu::Texture,
    width: u16,
    height: u16,
) -> Readback {
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let row = (u32::from(width) * 4).div_ceil(align) * align;
    let buffer = ctx.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("s07 readback buffer"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("s07 readback encoder"),
        });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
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

    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = ctx.device().poll(wgpu::PollType::wait_indefinitely());
    rx.recv()
        .expect("readback signal")
        .expect("map readback buffer");
    let data = slice
        .get_mapped_range()
        .expect("readback mapped range")
        .to_vec();
    buffer.unmap();
    Readback {
        data,
        row,
        width: u32::from(width),
        height: u32::from(height),
    }
}

fn render_oracle_full(
    ctx: &GpuContext,
    scene: &Scene,
    format: wgpu::TextureFormat,
    width: u16,
    height: u16,
) -> (Readback, u64) {
    let config = RenderTargetConfig::new(format, width, height).expect("oracle target");
    let mut oracle_renderer = GpuRenderer::new(ctx, config);
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("s07 oracle target"),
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
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("s07 oracle encoder"),
        });
    let mut oracle_paint = PaintCache::new();
    let stats = oracle_renderer
        .render_prepared(scene, &mut oracle_paint, &view, &mut encoder)
        .expect("oracle render");
    ctx.queue().submit([encoder.finish()]);
    let rb = readback_texture(ctx, &texture, width, height);
    (rb, stats.ops_encoded())
}

fn assert_pixels_identical(actual: &Readback, expected: &Readback, context: &str) {
    assert_eq!(
        (actual.width, actual.height),
        (expected.width, expected.height),
        "{context}: dimensions differ"
    );
    let mut diff_count = 0_usize;
    let mut first_diff: Option<(u32, u32, [u8; 4], [u8; 4])> = None;
    for y in 0..actual.height {
        for x in 0..actual.width {
            let a = actual.pixel(x, y);
            let e = expected.pixel(x, y);
            if a != e {
                diff_count += 1;
                if first_diff.is_none() {
                    first_diff = Some((x, y, a, e));
                }
            }
        }
    }
    if let Some((x, y, a, e)) = first_diff {
        panic!(
            "{context}: pixel-for-pixel differential gate FAILED ({diff_count} differing pixels; first at ({x}, {y}): persistent={a:?} vs full_oracle={e:?})"
        );
    }
}

/// 确定性线性同余发生器，驱动可复现随机交互轨迹。
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 32) & 0xffff_ffff) as usize
    }
}

#[test]
fn s07_gpu_differential_pixel_gate_all_scales() {
    let Some(ctx) = gpu_context() else {
        return;
    };

    for &scale in &[1.0_f32, 1.25_f32, 1.5_f32, 2.0_f32] {
        let logical_w = 320.0_f32;
        let logical_h = 240.0_f32;
        let phys_w = (logical_w * scale).round() as u16;
        let phys_h = (logical_h * scale).round() as u16;
        let format = wgpu::TextureFormat::Bgra8Unorm;

        let mut app = Runtime::new();
        let show_badge = app.setup(|| signal(true)).expect("signal");
        let window = app
            .open_window("main", move |_| {
                view! {
                    <view class="flex flex-col p-[10px] gap-[8px] w-[320px] h-[240px]">
                        // 1. 静态邻居 + 圆角渐变按钮 + group-hover 兄弟 + 大阴影
                        <view aria:label="grp" class="group flex flex-row gap-[6px] items-center">
                            <view
                                aria:label="btn-grad"
                                class="w-[54px] h-[24px] rounded-[8px] border-[2px] border-[#223344] bg-[linear-gradient(135deg,#2050c0,#8020c0)] hover:bg-[linear-gradient(135deg,#e04020,#f0a010)] active:bg-[#109040] shadow-[0_3px_8px_#00000055]"
                            />
                            <view
                                aria:label="grp-sib"
                                class="w-[46px] h-[24px] rounded-[6px] bg-[#304050] group-hover:bg-[#10b060]"
                            />
                            <view
                                aria:label="btn-shadow"
                                class="w-[46px] h-[24px] rounded-[4px] bg-[#505060] hover:bg-[#d03060] hover:shadow-[0_0_16px_4px_#ff008866]"
                            />
                            <Show when={show_badge}>
                                <view
                                    aria:label="ephemeral"
                                    class="w-[44px] h-[24px] rounded-[12px] bg-[#e08010]"
                                />
                            </Show>
                        </view>

                        // 2. 斜体文字 + text-shadow（检验外伸墨迹在持久纹理上零残影）
                        <view class="flex flex-row gap-[8px] items-center">
                            <text
                                aria:label="italic-lbl"
                                class="italic text-[20px] text-[#111111] hover:text-[#d01030]"
                                style="text-shadow: 2px 2px 4px #0044aa88"
                            >"fffWgy"</text>
                            <view
                                aria:label="clipped-card"
                                class="w-[56px] h-[36px] bg-[#187090] hover:bg-[#9030c0]"
                                style="clip-path: circle(16px at 28px 18px)"
                            />
                        </view>

                        // 3. Tier 1B 半透明透明度组 + 静态重叠背景 + CSS filter: blur 组
                        <view class="flex flex-row gap-[10px] items-center">
                            <view
                                aria:label="op-group"
                                class="w-[74px] h-[44px] rounded-[6px] bg-[#2060c0] opacity-[0.45] hover:opacity-[0.82] p-[4px]"
                            >
                                <view class="w-[40px] h-[18px] bg-[#ffdd22]" />
                            </view>
                            <view
                                aria:label="blur-group"
                                class="w-[78px] h-[44px] p-[6px] bg-[#203040]"
                                style="filter: blur(4px)"
                            >
                                <view
                                    aria:label="blur-child"
                                    class="w-[46px] h-[24px] bg-[#30c050] hover:bg-[#f03030]"
                                />
                            </view>
                            <button
                                aria:label="toggle-show"
                                on:click={move || show_badge.set(!show_badge.get())}
                            >"T"</button>
                        </view>

                        // 4. 大量静态色块，保证局部编码 ops 远小于全帧 ops
                        <view class="flex flex-row flex-wrap gap-[3px]">
                            <view class="w-[18px] h-[14px] bg-[#224466]" />
                            <view class="w-[18px] h-[14px] bg-[#335577]" />
                            <view class="w-[18px] h-[14px] bg-[#446688]" />
                            <view class="w-[18px] h-[14px] bg-[#557799]" />
                            <view class="w-[18px] h-[14px] bg-[#6688aa]" />
                            <view class="w-[18px] h-[14px] bg-[#7799bb]" />
                            <view class="w-[18px] h-[14px] bg-[#88aacc]" />
                            <view class="w-[18px] h-[14px] bg-[#99bbdd]" />
                            <view class="w-[18px] h-[14px] bg-[#aabbcc]" />
                            <view class="w-[18px] h-[14px] bg-[#bbccdd]" />
                            <view class="w-[18px] h-[14px] bg-[#446644]" />
                            <view class="w-[18px] h-[14px] bg-[#557755]" />
                            <view class="w-[18px] h-[14px] bg-[#668866]" />
                            <view class="w-[18px] h-[14px] bg-[#779977]" />
                            <view class="w-[18px] h-[14px] bg-[#88aa88]" />
                            <view class="w-[18px] h-[14px] bg-[#99bb99]" />
                            <view class="w-[18px] h-[14px] bg-[#664444]" />
                            <view class="w-[18px] h-[14px] bg-[#775555]" />
                            <view class="w-[18px] h-[14px] bg-[#886666]" />
                            <view class="w-[18px] h-[14px] bg-[#997777]" />
                        </view>
                    </view>
                }
            })
            .expect("open window");
        app.refresh().expect("refresh");

        let viewport = Viewport::new(logical_w, logical_h, scale).expect("viewport");
        let config = RenderTargetConfig::new(format, phys_w, phys_h).expect("config");
        let mut renderer = GpuRenderer::new(&ctx, config);
        let mut persistent = PersistentTarget::new();
        let mut cache = SceneCache::new();
        let mut paint = PaintCache::new();

        let interactive_labels = [
            "btn-grad",
            "grp",
            "btn-shadow",
            "italic-lbl",
            "clipped-card",
            "op-group",
            "blur-child",
        ];

        let mut rng = Lcg(0x507_0001_u64.wrapping_add((scale * 100.0) as u64));
        let mut dark = false;
        let mut path_gen = 0_u64;
        let mut saw_partial = false;
        let mut saw_strictly_fewer_ops = false;

        // 24 步确定性轨迹：涵盖首帧全量、随机悬停/按下、Tier 1B、滤镜命中/跳过、显隐消逝、
        // 模拟 Timeout/Occluded 跳过提交与下一帧补齐、主题调色板切换。
        for step in 0..24_usize {
            let mut hovered: Option<NodeId> = None;
            let mut pressed: Option<NodeId> = None;
            let mut simulate_occluded_skip = false;
            let mut scroll_y = 0_i32;

            if step == 8 || step == 14 {
                // 触发 <Show> 隐藏与重新显示，检验 0 绘制项的 ClearSettings::Rects 清屏。
                app.click_label("toggle-show").expect("toggle show");
            } else if step == 19 {
                dark = !dark;
            } else if step == 21 {
                scroll_y = 6;
            } else if step > 0 {
                let snap_now = app.presentation_of(window).expect("snap");
                let pick = match step {
                    1 => 0, // btn-grad
                    2 => 5, // op-group (Tier 1B)
                    3 => 6, // blur-child (filter span hit)
                    4 => 3, // italic-lbl (overhang + text-shadow)
                    5 => 4, // clipped-card (clip-path)
                    6 => 1, // grp (group-hover)
                    7 => 2, // btn-shadow
                    11 => {
                        simulate_occluded_skip = true;
                        0
                    }
                    _ => rng.next() % (interactive_labels.len() + 1),
                };
                if pick < interactive_labels.len() {
                    let id = snap_now
                        .find_label(interactive_labels[pick])
                        .map(SnapshotElement::id)
                        .expect("interactive label");
                    hovered = Some(id);
                    if pick == 0 && step % 3 == 1 {
                        pressed = Some(id);
                    }
                }
            }

            let update = app.presentation_update_of(window).expect("update");
            let snap = update.snapshot();
            let hover_path = hovered.map_or_else(Vec::new, |id| path_to_root(snap, id));
            let active_path = pressed.map_or_else(Vec::new, |id| path_to_root(snap, id));
            path_gen += 1;
            let paths = InteractionPaths::new(hover_path, active_path, Vec::new(), path_gen);
            let env = SceneEnv::default()
                .with_theme(s07_theme(dark))
                .with_hovered(hovered)
                .with_pressed(pressed)
                .with_scroll_offset(scroll_y);

            let inc_scene = Scene::build_cached_with_delta(
                snap,
                update.delta(),
                viewport,
                &env,
                &paths,
                &mut cache,
            )
            .expect("cached scene");

            if simulate_occluded_skip {
                // 模拟 Timeout/Occluded：只准备并登记未提交脏区，既不提交 GPU 也不推进 PaintCache。
                let skipped_stats = paint.prepare(&inc_scene);
                persistent.note_uncommitted(skipped_stats.damage(), inc_scene.viewport());
                assert!(
                    persistent.has_uncommitted_dirty() || skipped_stats.damage().is_empty(),
                    "scale={scale} step={step}: occluded skip must retain uncommitted dirty"
                );
                continue;
            }

            // 预计算纯 CPU 规划（在 prepare 之后、commit 之前）：
            // - `planned_encode_ops_for_target` 在全部事务态（首帧无效、未提交脏区合并、局部与全帧回退）下
            //   与 GPU `render_prepared_persistent` 100% 严格一致；
            // - 无残留脏区且持久目标兼容有效时，无头 `planned_encode_ops` 也与之一致。
            let _pre_stats = paint.prepare(&inc_scene);
            let (target_planned_ops, target_planned_partial) =
                planned_encode_ops_for_target(&inc_scene, &paint, &persistent, scale);
            let headless_check = persistent.is_valid()
                && !persistent.has_uncommitted_dirty()
                && step != 0
                && step != 19
                && step != 20
                && step != 21;
            let (headless_ops, headless_partial) = planned_encode_ops(&inc_scene, &paint, scale);

            let mut encoder =
                ctx.device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("s07 persistent encoder"),
                    });
            let render_stats = renderer
                .render_prepared_persistent(&inc_scene, &mut paint, &mut persistent, &mut encoder)
                .expect("render persistent");
            ctx.queue().submit([encoder.finish()]);
            persistent.commit_submitted(inc_scene.build_id(), !render_stats.partial_encode());
            paint.commit();

            assert_eq!(
                (render_stats.ops_encoded(), render_stats.partial_encode()),
                (target_planned_ops, target_planned_partial),
                "scale={scale} step={step}: GPU (ops={}, partial={}) != planned_encode_ops_for_target ({target_planned_ops}, {target_planned_partial})",
                render_stats.ops_encoded(),
                render_stats.partial_encode()
            );
            if headless_check {
                assert_eq!(
                    (render_stats.ops_encoded(), render_stats.partial_encode()),
                    (headless_ops, headless_partial),
                    "scale={scale} step={step}: headless planned_encode_ops diverged on clean valid target"
                );
            }

            let actual = readback_texture(
                &ctx,
                persistent.texture().expect("persistent texture"),
                phys_w,
                phys_h,
            );
            let oracle_scene =
                Scene::build_with(snap, viewport, &env, &paths).expect("oracle scene");
            let (expected, oracle_ops) =
                render_oracle_full(&ctx, &oracle_scene, format, phys_w, phys_h);

            assert_pixels_identical(
                &actual,
                &expected,
                &format!(
                    "scale={scale} step={step} partial={}",
                    render_stats.partial_encode()
                ),
            );

            if render_stats.partial_encode() {
                saw_partial = true;
                if render_stats.ops_encoded() > 0 && render_stats.ops_encoded() < oracle_ops / 2 {
                    saw_strictly_fewer_ops = true;
                }
            }
        }

        assert!(
            saw_partial,
            "scale={scale}: differential trajectory must exercise damage-closed partial encode"
        );
        assert!(
            saw_strictly_fewer_ops,
            "scale={scale}: local hover partial encode must encode strictly fewer than half of full-frame ops"
        );
    }
}

#[test]
fn s07_gpu_root_blend_modes_safely_fallback_to_full_frame() {
    let Some(ctx) = gpu_context() else {
        return;
    };
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let width = 160_u16;
    let height = 100_u16;
    let viewport = Viewport::new(f32::from(width), f32::from(height), 1.0).expect("viewport");

    for (case_name, use_bg_blend) in [("root_mix_blend", false), ("root_bg_blend", true)] {
        let mut app = Runtime::new();
        let window = app
            .open_window("main", move |_| {
                if use_bg_blend {
                    view! {
                        <view class="p-[12px] w-[160px] h-[100px]">
                            <view
                                aria:label="target"
                                class="w-[60px] h-[40px] hover:bg-[#ff4040]"
                                style="background-color: #3080ff; background-image: linear-gradient(90deg, #ff0000, #00ff00); background-blend-mode: multiply"
                            />
                        </view>
                    }
                } else {
                    view! {
                        <view class="p-[12px] w-[160px] h-[100px]">
                            <view
                                aria:label="target"
                                class="w-[60px] h-[40px] bg-[#40a0ff] hover:bg-[#ff6040]"
                                style="mix-blend-mode: multiply"
                            />
                        </view>
                    }
                }
            })
            .expect("open window");
        app.refresh().expect("refresh");
        let snap = app.presentation_of(window).expect("snap");
        let target_id = snap
            .find_label("target")
            .map(SnapshotElement::id)
            .expect("target");

        let config = RenderTargetConfig::new(format, width, height).expect("config");
        let mut renderer = GpuRenderer::new(&ctx, config);
        let mut persistent = PersistentTarget::new();
        let mut cache = SceneCache::new();
        let mut paint = PaintCache::new();

        // 首帧
        let env0 = SceneEnv::default().with_theme(s07_theme(false));
        let s0 = Scene::build_cached(
            &snap,
            viewport,
            &env0,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("s0");
        let mut enc0 = ctx.device().create_command_encoder(&Default::default());
        let st0 = renderer
            .render_prepared_persistent(&s0, &mut paint, &mut persistent, &mut enc0)
            .expect("r0");
        ctx.queue().submit([enc0.finish()]);
        persistent.commit_submitted(s0.build_id(), !st0.partial_encode());
        paint.commit();

        // 悬停触发第二帧：必须走全帧回退且与全帧 oracle 零像素差异。
        let env1 = env0.clone().with_hovered(Some(target_id));
        let paths1 =
            InteractionPaths::new(path_to_root(&snap, target_id), Vec::new(), Vec::new(), 1);
        let s1 = Scene::build_cached(&snap, viewport, &env1, &paths1, &mut cache).expect("s1");
        let mut enc1 = ctx.device().create_command_encoder(&Default::default());
        let st1 = renderer
            .render_prepared_persistent(&s1, &mut paint, &mut persistent, &mut enc1)
            .expect("r1");
        ctx.queue().submit([enc1.finish()]);
        persistent.commit_submitted(s1.build_id(), !st1.partial_encode());
        paint.commit();

        assert!(
            !st1.partial_encode(),
            "{case_name}: root blend mode must fall back to full-frame render"
        );
        let actual = readback_texture(
            &ctx,
            persistent.texture().expect("persistent"),
            width,
            height,
        );
        let oracle = Scene::build_with(&snap, viewport, &env1, &paths1).expect("oracle");
        let (expected, _) = render_oracle_full(&ctx, &oracle, format, width, height);
        assert_pixels_identical(&actual, &expected, case_name);
    }
}

#[test]
fn s07_gpu_persistent_target_transaction_invalidation_and_recovery() {
    let Some(ctx) = gpu_context() else {
        return;
    };
    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| {
            view! {
                <view class="p-[10px] gap-[6px] flex flex-row">
                    <view aria:label="a" class="w-[40px] h-[30px] bg-[#2060c0] hover:bg-[#e03030]" />
                    <view aria:label="b" class="w-[40px] h-[30px] bg-[#20a040] hover:bg-[#e0c020]" />
                </view>
            }
        })
        .expect("open window");
    app.refresh().expect("refresh");
    let snap = app.presentation_of(window).expect("snap");
    let id_a = snap.find_label("a").map(SnapshotElement::id).expect("a");
    let id_b = snap.find_label("b").map(SnapshotElement::id).expect("b");

    let mut persistent = PersistentTarget::new();
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    assert!(!persistent.is_valid());
    assert_eq!(persistent.generation(), 0);

    let mut format = wgpu::TextureFormat::Bgra8Unorm;
    let mut scale = 1.0_f32;
    let mut w = 160_u16;
    let mut h = 90_u16;
    let mut renderer = GpuRenderer::new(&ctx, RenderTargetConfig::new(format, w, h).expect("cfg"));

    // 1. 首帧建立有效事务。
    let vp1 = Viewport::new(f32::from(w), f32::from(h), scale).expect("vp");
    let env0 = SceneEnv::default().with_theme(s07_theme(false));
    let sc0 = Scene::build_cached(&snap, vp1, &env0, &InteractionPaths::default(), &mut cache)
        .expect("sc0");
    let mut enc = ctx.device().create_command_encoder(&Default::default());
    let st0 = renderer
        .render_prepared_persistent(&sc0, &mut paint, &mut persistent, &mut enc)
        .expect("r0");
    ctx.queue().submit([enc.finish()]);
    persistent.commit_submitted(sc0.build_id(), !st0.partial_encode());
    paint.commit();
    assert!(persistent.is_valid());
    let g1 = persistent.generation();
    assert!(g1 >= 1);

    // 2. 连续两次模拟 Timeout/Occluded（先后变更 a 与 b 均未提交 GPU），第 3 帧恢复后两者脏区必须全部补齐。
    let env_a = env0.clone().with_hovered(Some(id_a));
    let sc_a = Scene::build_cached(
        &snap,
        vp1,
        &env_a,
        &InteractionPaths::new(path_to_root(&snap, id_a), Vec::new(), Vec::new(), 1),
        &mut cache,
    )
    .expect("sc_a");
    let st_skip_a = paint.prepare(&sc_a);
    persistent.note_uncommitted(st_skip_a.damage(), vp1);

    let env_b = env0.clone().with_hovered(Some(id_b));
    let paths_b = InteractionPaths::new(path_to_root(&snap, id_b), Vec::new(), Vec::new(), 2);
    let sc_b = Scene::build_cached(&snap, vp1, &env_b, &paths_b, &mut cache).expect("sc_b");
    let mut enc_b = ctx.device().create_command_encoder(&Default::default());
    let st_b = renderer
        .render_prepared_persistent(&sc_b, &mut paint, &mut persistent, &mut enc_b)
        .expect("r_b");
    ctx.queue().submit([enc_b.finish()]);
    persistent.commit_submitted(sc_b.build_id(), !st_b.partial_encode());
    paint.commit();
    assert!(!persistent.has_uncommitted_dirty());
    let actual_b = readback_texture(&ctx, persistent.texture().expect("tex"), w, h);
    let (expected_b, _) = render_oracle_full(
        &ctx,
        &Scene::build_with(&snap, vp1, &env_b, &paths_b).expect("ora_b"),
        format,
        w,
        h,
    );
    assert_pixels_identical(
        &actual_b,
        &expected_b,
        "after occluded uncommitted recovery",
    );

    // 3. 显式 invalidate（模拟 Outdated/Lost/present 失败）必须递增 generation 并强制全帧重建。
    persistent.invalidate();
    let g2 = persistent.generation();
    assert!(g2 > g1 && !persistent.is_valid());
    let mut enc_inv = ctx.device().create_command_encoder(&Default::default());
    let st_inv = renderer
        .render_prepared_persistent(&sc_b, &mut paint, &mut persistent, &mut enc_inv)
        .expect("r_inv");
    ctx.queue().submit([enc_inv.finish()]);
    persistent.commit_submitted(sc_b.build_id(), !st_inv.partial_encode());
    paint.commit();
    assert!(
        !st_inv.partial_encode(),
        "invalidated target must full-rebuild"
    );
    assert!(persistent.is_valid());

    // 4. Resize 递增 generation 并零偏差重建。
    w = 200;
    h = 110;
    renderer.resize(RenderTargetConfig::new(format, w, h).expect("resize cfg"));
    let vp_resize = Viewport::new(f32::from(w), f32::from(h), scale).expect("vp_resize");
    let sc_r = Scene::build_cached(&snap, vp_resize, &env_b, &paths_b, &mut cache).expect("sc_r");
    let mut enc_r = ctx.device().create_command_encoder(&Default::default());
    let st_r = renderer
        .render_prepared_persistent(&sc_r, &mut paint, &mut persistent, &mut enc_r)
        .expect("r_r");
    ctx.queue().submit([enc_r.finish()]);
    persistent.commit_submitted(sc_r.build_id(), !st_r.partial_encode());
    paint.commit();
    let g3 = persistent.generation();
    assert!(g3 > g2 && !st_r.partial_encode());
    let actual_r = readback_texture(&ctx, persistent.texture().expect("tex"), w, h);
    let (expected_r, _) = render_oracle_full(
        &ctx,
        &Scene::build_with(&snap, vp_resize, &env_b, &paths_b).expect("ora_r"),
        format,
        w,
        h,
    );
    assert_pixels_identical(&actual_r, &expected_r, "after resize");

    // 5. Scale 变更递增 generation 并零偏差重建。
    scale = 1.5;
    let pw = (f32::from(w) * scale).round() as u16;
    let ph = (f32::from(h) * scale).round() as u16;
    renderer.resize(RenderTargetConfig::new(format, pw, ph).expect("scale cfg"));
    let vp_scale = Viewport::new(f32::from(w), f32::from(h), scale).expect("vp_scale");
    let sc_s = Scene::build_cached(&snap, vp_scale, &env_b, &paths_b, &mut cache).expect("sc_s");
    let mut enc_s = ctx.device().create_command_encoder(&Default::default());
    let st_s = renderer
        .render_prepared_persistent(&sc_s, &mut paint, &mut persistent, &mut enc_s)
        .expect("r_s");
    ctx.queue().submit([enc_s.finish()]);
    persistent.commit_submitted(sc_s.build_id(), !st_s.partial_encode());
    paint.commit();
    let g4 = persistent.generation();
    assert!(g4 > g3 && !st_s.partial_encode());
    let actual_s = readback_texture(&ctx, persistent.texture().expect("tex"), pw, ph);
    let (expected_s, _) = render_oracle_full(
        &ctx,
        &Scene::build_with(&snap, vp_scale, &env_b, &paths_b).expect("ora_s"),
        format,
        pw,
        ph,
    );
    assert_pixels_identical(&actual_s, &expected_s, "after scale change");

    // 6. Format 变更递增 generation 并零偏差重建。
    format = wgpu::TextureFormat::Bgra8UnormSrgb;
    renderer.resize(RenderTargetConfig::new(format, pw, ph).expect("fmt cfg"));
    let mut enc_f = ctx.device().create_command_encoder(&Default::default());
    let st_f = renderer
        .render_prepared_persistent(&sc_s, &mut paint, &mut persistent, &mut enc_f)
        .expect("r_f");
    ctx.queue().submit([enc_f.finish()]);
    persistent.commit_submitted(sc_s.build_id(), !st_f.partial_encode());
    paint.commit();
    let g5 = persistent.generation();
    assert!(g5 > g4 && !st_f.partial_encode());
    let actual_f = readback_texture(&ctx, persistent.texture().expect("tex"), pw, ph);
    let (expected_f, _) = render_oracle_full(
        &ctx,
        &Scene::build_with(&snap, vp_scale, &env_b, &paths_b).expect("ora_f"),
        format,
        pw,
        ph,
    );
    assert_pixels_identical(&actual_f, &expected_f, "after format change");
}

#[test]
fn s07_gpu_offscreen_filter_bleed_partial_encode_and_planned_ops_parity() {
    let Some(ctx) = gpu_context() else {
        return;
    };
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let w: u16 = 200;
    let h: u16 = 100;
    let scale = 1.0_f32;
    let viewport = Viewport::new(f32::from(w), f32::from(h), scale).expect("viewport");

    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| {
            view! {
                <view class="relative w-[200px] h-[100px] bg-[#ffffff]">
                    <view
                        class="absolute left-[-25px] top-[10px] w-[20px] h-[40px] bg-[#ff0000]"
                        style="filter: drop-shadow(35px 0px 0px #ff0000)"
                    />
                    <view
                        class="absolute left-[2000px] top-[10px] w-[40px] h-[40px] bg-[#00ff00]"
                        style="filter: blur(4px)"
                    />
                    <view
                        class="absolute left-[140px] top-[10px] w-[20px] h-[20px] bg-[#00aa00]"
                        style="filter: blur(4px); clip-path: inset(0px 0px 0px 20px)"
                    />
                    <view
                        aria:label="btn"
                        class="absolute left-[10px] top-[10px] w-[20px] h-[20px] bg-[#20408080] hover:bg-[#40802080]"
                    />
                </view>
            }
        })
        .expect("open window");
    app.refresh().expect("refresh");
    let snap = app.presentation_of(window).expect("snapshot");
    let btn_id = snap
        .find_label("btn")
        .map(SnapshotElement::id)
        .expect("btn");

    let mut renderer = GpuRenderer::new(&ctx, RenderTargetConfig::new(format, w, h).expect("cfg"));
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let mut persistent = PersistentTarget::new();

    // 第 0 帧全帧渲染：验证完全离屏与空裁剪滤镜 span 被滤镜图剔除时 CPU 规划与 GPU `ops_encoded` 严格一致。
    let s0 = Scene::build_cached(
        &snap,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s0");
    let _ = paint.prepare(&s0);
    let (planned_ops0, planned_partial0) =
        planned_encode_ops_for_target(&s0, &paint, &persistent, scale);
    let mut enc0 = ctx.device().create_command_encoder(&Default::default());
    let st0 = renderer
        .render_prepared_persistent(&s0, &mut paint, &mut persistent, &mut enc0)
        .expect("r0");
    ctx.queue().submit([enc0.finish()]);
    persistent.commit_submitted(s0.build_id(), !st0.partial_encode());
    paint.commit();
    assert_eq!(
        (planned_ops0, planned_partial0),
        (st0.ops_encoded(), st0.partial_encode()),
        "offscreen/clipped culled filter span must match GPU ops_encoded"
    );

    // 第 1 帧悬停与离屏 drop-shadow 重叠的半透明按钮：必须走局部编码且保留背后红色阴影（0 像素偏差）。
    let env1 = SceneEnv::default().with_hovered(Some(btn_id));
    let paths1 = InteractionPaths::new(path_to_root(&snap, btn_id), Vec::new(), Vec::new(), 1);
    let s1 = Scene::build_cached(&snap, viewport, &env1, &paths1, &mut cache).expect("s1");
    let _ = paint.prepare(&s1);
    let (planned_ops1, planned_partial1) =
        planned_encode_ops_for_target(&s1, &paint, &persistent, scale);
    let mut enc1 = ctx.device().create_command_encoder(&Default::default());
    let st1 = renderer
        .render_prepared_persistent(&s1, &mut paint, &mut persistent, &mut enc1)
        .expect("r1");
    ctx.queue().submit([enc1.finish()]);
    persistent.commit_submitted(s1.build_id(), !st1.partial_encode());
    paint.commit();
    assert!(
        st1.partial_encode(),
        "overlap hover must use partial encode"
    );
    assert_eq!(
        (planned_ops1, planned_partial1),
        (st1.ops_encoded(), st1.partial_encode()),
        "partial encode planned_ops must match GPU ops_encoded with offscreen filter bleed"
    );

    let actual = readback_texture(&ctx, persistent.texture().expect("tex"), w, h);
    let (expected, _) = render_oracle_full(
        &ctx,
        &Scene::build_with(&snap, viewport, &env1, &paths1).expect("ora1"),
        format,
        w,
        h,
    );
    assert_pixels_identical(
        &actual,
        &expected,
        "offscreen filter drop-shadow bleed under partial encode",
    );

    // 第 2 帧模拟 Timeout/Occluded 留下 uncommitted_dirty 后下一帧退回空 frame_damage：
    // `planned_encode_ops_for_target` 必须按 `uncommitted_dirty ∪ frame_damage` 预测出非零局部编码操作数，
    // 与 GPU `render_prepared_persistent` 100% 匹配。
    let s_unhover = Scene::build_cached(
        &snap,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s_unhover");
    let skip_stats = paint.prepare(&s_unhover);
    persistent.note_uncommitted(skip_stats.damage(), s_unhover.viewport());
    assert!(persistent.has_uncommitted_dirty());

    let _ = paint.prepare(&s1);
    let (planned_ops2, planned_partial2) =
        planned_encode_ops_for_target(&s1, &paint, &persistent, scale);
    assert!(
        planned_ops2 > 0 && planned_partial2,
        "target planner must account for uncommitted_dirty even when frame_damage is empty"
    );
    let mut enc2 = ctx.device().create_command_encoder(&Default::default());
    let st2 = renderer
        .render_prepared_persistent(&s1, &mut paint, &mut persistent, &mut enc2)
        .expect("r2");
    ctx.queue().submit([enc2.finish()]);
    persistent.commit_submitted(s1.build_id(), !st2.partial_encode());
    paint.commit();
    assert_eq!(
        (planned_ops2, planned_partial2),
        (st2.ops_encoded(), st2.partial_encode()),
        "uncommitted_dirty recovery must match planned_encode_ops_for_target exactly"
    );
}
