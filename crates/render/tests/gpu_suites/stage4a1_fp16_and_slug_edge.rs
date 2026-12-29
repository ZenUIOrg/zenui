//! Stage 4A-1 专项回归：离屏货架重排 0-LSB 场景空间抖动不变性、`Rgba16Float` 全路径线性色彩与零 8-bit 抖动，
//! 以及 `slug_text.wgsl` 极浅二次曲线相对阈值与无实根拱形权重隔离实机 GPU 验证。

use super::{
    BindGroupDescriptor, BindSlotEntry, BindSlotResource, BindingSlotKind, BlendMode,
    BufferDescriptor, BufferUsages, ClearColor, ColorAttachment, ColorTargetState, ColorWrites,
    CommandRecorder, Extent3d, GpuRenderer, InteractionPaths, LiveResourceCounts, LoadOp, Origin3d,
    PaintCache, PersistentTarget, PrimitiveTopology, RenderDevice, RenderPassDescriptor,
    RenderPipelineDescriptor, RenderTargetConfig, Runtime, Scene, SceneCache,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, StoreOp, TargetOpacityClass, TextureCopyOrigin, TextureDataLayout,
    TextureDescriptor, TextureFormat, TextureUsages, TextureViewDescriptor, VertexAttribute,
    VertexBufferLayout, VertexFormat, VertexStepMode, Viewport, aot_shaders, context,
    render_persistent, render_scene_fp16, render_scene_rgba, signal, view, white_env,
};
use zenui_render::{ImageAsset, ImageInfo, ImageRegistry};

#[test]
fn stage4a1_fp16_parity_offscreen_dither_invariance_and_slug_edge_stability() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    // 1. 离屏货架重排（filter_graph 与 SdfOpacityScratch）局部提交 0-LSB 场景空间抖动不变性。
    {
        let (w, h) = (320_u16, 150_u16);
        let mut app = Runtime::new();
        app.mount(|| {
            let flipped = signal(false);
            view! {
                <view style="width: 320px; height: 150px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 96px; height: 56px; filter: opacity(0.95); background-color: #202020" />
                    <view style="position: absolute; left: 112px; top: 0px; width: 200px; height: 56px; filter: opacity(0.95); background-image: linear-gradient(90deg, #101010 0%, #121212 50%, #141414 100%)" />
                    <view style="position: absolute; left: 0px; top: 72px; width: 96px; height: 56px; opacity: 0.5; background-color: #202020" />
                    <view style="position: absolute; left: 112px; top: 72px; width: 200px; height: 56px; opacity: 0.5; background-image: linear-gradient(90deg, #101010 0%, #141414 100%)" />
                    <button
                        aria:label="repack-badge"
                        style="position: absolute; left: 200px; top: 44px; width: 32px; height: 40px"
                        style:background-color={move || String::from(if flipped.get() { "#2563eb" } else { "#dc2626" })}
                        on:click={move |_| flipped.set(true)}
                    />
                </view>
            }
        })
        .expect("mount offscreen dither scene");
        let vp = Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp");
        let env = white_env();
        let mut cache = SceneCache::new();
        let u_a = app.presentation_update().expect("u_a");
        let sc_a = Scene::build_cached_with_delta(
            u_a.snapshot(),
            u_a.delta(),
            vp,
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc_a");
        let btn = u_a
            .snapshot()
            .find_label("repack-badge")
            .expect("badge")
            .id();
        app.click_node(btn).expect("click");
        let u_b = app.presentation_update().expect("u_b");
        let sc_b = Scene::build_cached_with_delta(
            u_b.snapshot(),
            u_b.delta(),
            vp,
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc_b");
        let mut r_full = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, w, h).expect("cfg"),
        );
        let full_b = render_scene_rgba(&ctx, &mut r_full, &sc_b, w, h);
        let mut r_pers = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, w, h).expect("cfg"),
        );
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();
        let s0 =
            render_persistent(&ctx, &mut r_pers, &sc_a, &mut paint, &mut persistent).expect("p0");
        persistent.commit_submitted(1, !s0.partial_encode());
        paint.commit();
        let s1 =
            render_persistent(&ctx, &mut r_pers, &sc_b, &mut paint, &mut persistent).expect("p1");
        assert!(
            s1.partial_encode(),
            "offscreen repack scene must take partial encode"
        );
        persistent.commit_submitted(2, !s1.partial_encode());
        paint.commit();
        let rb = ctx
            .readback_texture(
                persistent.texture_id().expect("tex"),
                Extent3d::d2(u32::from(w), u32::from(h)),
                TextureFormat::Bgra8Unorm,
            )
            .expect("rb");
        let mut pers_b = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
        for y in 0..u32::from(h) {
            for x in 0..u32::from(w) {
                let p = rb.pixel_4(x, y).expect("px");
                pers_b.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
            }
        }
        assert_eq!(
            pers_b, full_b,
            "filter_graph + SdfOpacityScratch shelf repack must preserve 0-LSB scene-space TPDF parity"
        );
    }

    // 2. Rgba16Float 暗部渐变零 8-bit 抖动噪点 + Tier-0/Tier-1 `in srgb` 渐变中点对等 + 全路径（Tier-1 纯色/多色标、图像、占位框、drop-shadow）线性一致。
    {
        let (w, h) = (360_u16, 220_u16);
        let gray_img = ImageAsset::from_pixels(
            ImageInfo::new(2, 2).expect("i"),
            [128, 128, 128, 255].repeat(4),
        )
        .expect("img");
        let env = white_env().with_images(ImageRegistry::new().with("gray", gray_img));
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 360px; height: 220px; background-color: #000000; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 360px; height: 48px; background-image: linear-gradient(90deg, #080808 0%, #101010 100%)" />
                    <view style="position: absolute; left: 16px; top: 64px; width: 56px; height: 56px; background-color: #808080; transform: rotate(10deg)" />
                    <view style="position: absolute; left: 96px; top: 64px; width: 64px; height: 56px; background-image: linear-gradient(90deg, #808080 0%, #808080 50%, #808080 100%)" />
                    <image name="gray" style="position: absolute; left: 180px; top: 64px; width: 64px; height: 56px; object-fit: fill; image-rendering: pixelated" />
                    <image style="position: absolute; left: 264px; top: 64px; width: 64px; height: 56px" />
                    // Tier-0 Mode 2.0 (2-stop) vs Tier-1 (3-stop) `in srgb` 渐变中点必须同为 srgb_to_lin(0.5) ≈ 0.214，而非 0.50。
                    <view style="position: absolute; left: 16px; top: 136px; width: 100px; height: 28px; background-image: linear-gradient(90deg, #000000 0%, #ffffff 100%)" />
                    <view style="position: absolute; left: 16px; top: 172px; width: 100px; height: 28px; background-image: linear-gradient(90deg, #000000 0%, #808080 50%, #ffffff 100%)" />
                    // CSS `filter: drop-shadow` 在 Rgba16Float 线性池上须同步线性化 #808080 -> ~0.2159。
                    <view style="position: absolute; left: 150px; top: 144px; width: 40px; height: 40px; background-color: #808080; filter: drop-shadow(56px 0px 0px #808080)" />
                </view>
            }
        })
        .expect("mount fp16 parity");
        let sc = Scene::build_cached(
            &app.presentation().expect("snap"),
            Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp"),
            &env,
            &InteractionPaths::default(),
            &mut SceneCache::new(),
        )
        .expect("sc");
        let mut r_fp16 = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Rgba16Float, w, h).expect("cfg"),
        );
        let px = render_scene_fp16(&ctx, &mut r_fp16, &sc, w, h);
        // 暗部线性渐变在 Rgba16Float 上严禁施加 ±0.5/255 8-bit 线性抖动（同列垂直波动 <= 1e-4）。
        for x in [20_usize, 180, 340] {
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            for y in 6..42_usize {
                let r = px[y * usize::from(w) + x][0];
                lo = lo.min(r);
                hi = hi.max(r);
            }
            assert!(
                hi - lo <= 1e-4,
                "Rgba16Float dark gradient col {x} must have zero 8-bit TPDF noise, span={}",
                hi - lo
            );
        }
        let srgb_to_lin = |u: u8| -> f32 {
            let v = f32::from(u) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let expected_mid = srgb_to_lin(128);
        let ctrl = sc.palette().control;
        let expected_ctrl = [
            srgb_to_lin(ctrl[0]),
            srgb_to_lin(ctrl[1]),
            srgb_to_lin(ctrl[2]),
        ];
        for (name, cx, cy, exp) in [
            (
                "Tier-1 rotated solid",
                44_usize,
                92_usize,
                [expected_mid; 3],
            ),
            ("Tier-1 3-stop constant", 128, 92, [expected_mid; 3]),
            ("uploaded ImageAsset", 212, 92, [expected_mid; 3]),
            ("placeholder <image>", 296, 92, expected_ctrl),
            (
                "Tier-0 2-stop gradient midpoint",
                66,
                150,
                [expected_mid; 3],
            ),
            (
                "Tier-1 3-stop gradient midpoint",
                66,
                186,
                [expected_mid; 3],
            ),
            ("filter drop-shadow #808080", 226, 164, [expected_mid; 3]),
        ] {
            let p = px[cy * usize::from(w) + cx];
            assert!(
                (p[0] - exp[0]).abs() < 0.015
                    && (p[1] - exp[1]).abs() < 0.015
                    && (p[2] - exp[2]).abs() < 0.015,
                "{name} on Rgba16Float must linearize to {exp:?}, got {p:?}"
            );
        }
        let t0_mid = px[150 * usize::from(w) + 66];
        let t1_mid = px[186 * usize::from(w) + 66];
        assert!(
            (t0_mid[0] - t1_mid[0]).abs() < 0.01,
            "Tier-0 Mode 2.0 ({t0_mid:?}) and Tier-1 ({t1_mid:?}) `in srgb` midpoints must agree on Rgba16Float"
        );
    }

    // 3. Slug WGSL 实机求根回归：极浅二次曲线相对阈值 + 无交点拱形（code==0x0101u, disc<0）不污染边缘权重。
    {
        let dev = ctx.backend_device();
        let vp_bgl = dev
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("slug edge vp bgl"),
                entries: &[
                    StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                        kind: BindingSlotKind::UniformBuffer {
                            dynamic_offset: true,
                            min_size: 80,
                        },
                    },
                    StaticBindSlotEntry {
                        binding: 1,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: false },
                    },
                    StaticBindSlotEntry {
                        binding: 2,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 64 },
                    },
                ],
            })
            .expect("vp bgl");
        let slug_bgl = dev
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("slug edge storage bgl"),
                entries: &[
                    StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
                    },
                    StaticBindSlotEntry {
                        binding: 1,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
                    },
                ],
            })
            .expect("slug bgl");
        let attrs = [
            VertexAttribute {
                format: VertexFormat::Float32x4,
                offset: 0,
                shader_location: 0,
            },
            VertexAttribute {
                format: VertexFormat::Float32x4,
                offset: 16,
                shader_location: 1,
            },
            VertexAttribute {
                format: VertexFormat::Float32x4,
                offset: 32,
                shader_location: 2,
            },
            VertexAttribute {
                format: VertexFormat::Float32x4,
                offset: 48,
                shader_location: 3,
            },
            VertexAttribute {
                format: VertexFormat::Float32x4,
                offset: 64,
                shader_location: 4,
            },
            VertexAttribute {
                format: VertexFormat::Float32x4,
                offset: 80,
                shader_location: 5,
            },
            VertexAttribute {
                format: VertexFormat::Uint32x4,
                offset: 96,
                shader_location: 6,
            },
        ];
        let pipe = dev
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("slug edge test pipe"),
                bind_slot_layouts: &[vp_bgl, slug_bgl],
                root_constants_bytes: 0,
                shader: ShaderModuleDescriptor {
                    label: Some("slug edge test shader"),
                    source: ShaderSourcePayload::Aot(aot_shaders::SLUG_TEXT.payload()),
                    vertex_entry: Some("vs_slug_text"),
                    fragment_entry: Some("fs_slug_text"),
                    compute_entry: None,
                    sha256: Some(aot_shaders::SLUG_TEXT.artifact_sha256),
                },
                vertex_buffers: &[VertexBufferLayout {
                    array_stride: 112,
                    step_mode: VertexStepMode::Instance,
                    attributes: &attrs,
                }],
                topology: PrimitiveTopology::TriangleStrip,
                color_targets: &[ColorTargetState {
                    format: TextureFormat::Rgba8Unorm,
                    blend: BlendMode::PremultipliedSrcOver,
                    write_mask: ColorWrites::ALL,
                }],
                depth_stencil: None,
            })
            .expect("slug pipe");
        // 字形 A（曲线 0..8）：外 CCW 框 [-0.6,0.6]x[-0.5,0.5] + 内 CW 孔（极浅顶边 (0,3e-6)->(0.05,3.11e-6)->(0.10,-1e-6)）
        // 字形 B（曲线 8..13）：水平条 [0,1]x[0,0.5] + 位于 y=0 上方且无实根的拱形 ((0.2,-0.15),(0.5,0.05),(0.8,-0.15))
        let mut curves: Vec<[f32; 4]> = Vec::new();
        let mut push_q = |p0: [f32; 2], p1: [f32; 2], p2: [f32; 2]| {
            curves.push([p0[0], p0[1], p1[0], p1[1]]);
            curves.push([p2[0], p2[1], 0.0, 0.0]);
        };
        let push_l =
            |a: [f32; 2], b: [f32; 2], dst: &mut dyn FnMut([f32; 2], [f32; 2], [f32; 2])| {
                dst(a, [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5], b);
            };
        push_l([-0.6, -0.5], [-0.6, 0.5], &mut push_q);
        push_l([-0.6, 0.5], [0.6, 0.5], &mut push_q);
        push_l([0.6, 0.5], [0.6, -0.5], &mut push_q);
        push_l([0.6, -0.5], [-0.6, -0.5], &mut push_q);
        push_q([0.0, 3e-6], [0.05, 3.11e-6], [0.10, -1e-6]);
        push_l([0.10, -1e-6], [0.10, 0.2], &mut push_q);
        push_l([0.10, 0.2], [0.0, 0.2], &mut push_q);
        push_l([0.0, 0.2], [0.0, 3e-6], &mut push_q);
        push_l([0.0, 0.0], [0.0, 0.5], &mut push_q);
        push_l([0.0, 0.5], [1.0, 0.5], &mut push_q);
        push_l([1.0, 0.5], [1.0, 0.0], &mut push_q);
        push_l([1.0, 0.0], [0.0, 0.0], &mut push_q);
        push_q([0.2, -0.15], [0.5, 0.05], [0.8, -0.15]);

        let bands: Vec<[u32; 4]> = vec![
            [8, 5, 16, 4],
            [20, 3, 24, 3],
            [2, 4, 5, 7],
            [0, 0, 0, 0],
            [1, 6, 4, 3],
            [10, 12, 8, 0],
            [9, 12, 11, 0],
        ];
        let curve_bytes: Vec<u8> = curves
            .iter()
            .flat_map(|v| v.iter().flat_map(|f| f.to_le_bytes()))
            .collect();
        let band_bytes: Vec<u8> = bands
            .iter()
            .flat_map(|v| v.iter().flat_map(|u| u.to_le_bytes()))
            .collect();
        let (tw, th) = (400_u32, 200_u32);
        let mut vp_bytes = [0_u8; 80];
        for (i, v) in [2.0 / tw as f32, 2.0 / th as f32, tw as f32, th as f32]
            .iter()
            .enumerate()
        {
            vp_bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        vp_bytes[16..20].copy_from_slice(&16_u32.to_le_bytes());
        let vp_buf = dev
            .create_buffer(&BufferDescriptor {
                label: None,
                size: 80,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
            .expect("vp");
        let c_buf = dev
            .create_buffer(&BufferDescriptor {
                label: None,
                size: curve_bytes.len() as u64,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            })
            .expect("cb");
        let b_buf = dev
            .create_buffer(&BufferDescriptor {
                label: None,
                size: band_bytes.len() as u64,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            })
            .expect("bb");
        let mut inst_bytes = Vec::with_capacity(224);
        let mut push_inst = |ox: f32, oy: f32, ax: f32, ay: f32, em: [f32; 4], band_base: u32| {
            for arr in [
                [ox, oy, ax, 0.0],
                [0.0, ay, 0.0, 0.0],
                em,
                [0.0, 0.0, tw as f32, th as f32],
                [1.0, 1.0, 1.0, 1.0],
                [1.0, 1.0, 0.0, 0.0],
            ] {
                for f in arr {
                    inst_bytes.extend_from_slice(&f.to_le_bytes());
                }
            }
            for u in [band_base, 1_u32, 0, 0] {
                inst_bytes.extend_from_slice(&u.to_le_bytes());
            }
        };
        push_inst(0.5, 0.5, 240.0, 200.0, [-0.6, -0.5, 0.6, 0.5], 0);
        push_inst(250.5, 50.5, 140.0, 120.0, [-0.2, -0.5, 1.2, 0.7], 1);
        let vb = dev
            .create_buffer(&BufferDescriptor {
                label: None,
                size: inst_bytes.len() as u64,
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            })
            .expect("vb");
        dev.write_buffer(vp_buf, 0, &vp_bytes).expect("wvp");
        dev.write_buffer(c_buf, 0, &curve_bytes).expect("wc");
        dev.write_buffer(b_buf, 0, &band_bytes).expect("wb");
        dev.write_buffer(vb, 0, &inst_bytes).expect("wvb");
        let mask_tex = dev
            .create_texture(&TextureDescriptor::d2(
                None,
                1,
                1,
                TextureFormat::R8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
            .expect("mt");
        dev.write_texture_region(
            TextureCopyOrigin {
                texture: mask_tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            &[255],
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 1,
                rows_per_image: Some(1),
            },
            Extent3d::d2(1, 1),
        )
        .expect("wmt");
        let mask_view = dev
            .create_texture_view(mask_tex, &TextureViewDescriptor::default())
            .expect("mv");
        let cc_buf = dev
            .create_buffer(&BufferDescriptor {
                label: None,
                size: 64,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            })
            .expect("cc");
        dev.write_buffer(cc_buf, 0, &[0_u8; 64]).expect("wcc");
        let vp_bg = dev
            .create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: vp_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: vp_buf,
                            offset: 0,
                            size: Some(80),
                        },
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::TextureView(mask_view),
                    },
                    BindSlotEntry {
                        binding: 2,
                        resource: BindSlotResource::Buffer {
                            buffer: cc_buf,
                            offset: 0,
                            size: None,
                        },
                    },
                ],
            })
            .expect("vpbg");
        let slug_bg = dev
            .create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: slug_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: c_buf,
                            offset: 0,
                            size: None,
                        },
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::Buffer {
                            buffer: b_buf,
                            offset: 0,
                            size: None,
                        },
                    },
                ],
            })
            .expect("sbg");
        let dst = dev
            .create_texture(&TextureDescriptor::d2(
                None,
                tw,
                th,
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst");
        let dst_view = dev
            .create_texture_view(dst, &TextureViewDescriptor::default())
            .expect("dv");
        let mut rec = dev.create_command_recorder(None);
        rec.begin_render_pass(&RenderPassDescriptor {
            label: None,
            color_attachments: &[ColorAttachment {
                view: dst_view,
                load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
                store_op: StoreOp::Store,
            }],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::AlphaBearing,
        });
        rec.set_pipeline(pipe);
        rec.set_bind_slots(0, vp_bg, &[0]);
        rec.set_bind_slots(1, slug_bg, &[]);
        rec.set_vertex_buffer(0, vb, 0, None);
        rec.draw(0..4, 0..2);
        rec.end_render_pass();
        let cb = dev.finish_recorder(rec);
        dev.submit(cb).expect("sub");
        let rb = dev
            .readback_texture(dst, Extent3d::d2(tw, th), TextureFormat::Rgba8Unorm)
            .expect("rb");
        // Glyph A (40, 100) => em = (-0.4, 0.0)：位于浅二次内孔左侧的实心茎部，覆盖率必须严格为 1.0（无缺失条纹）。
        let px_a = rb.pixel_4(40, 100).expect("px_a");
        assert_eq!(
            px_a[3], 255,
            "shallow quadratic counter must not punch horizontal streak at em=(-0.4,0), got {px_a:?}"
        );
        // Glyph B (320, 100) => em = (0.5, 0.0)：水平条上边缘，上方无交点拱形绝不能注入虚假 xwgt 将覆盖率减半。
        let px_b = rb.pixel_4(320, 100).expect("px_b");
        assert!(
            (122..=134).contains(&px_b[3]),
            "non-crossing arch (disc<0) must not halve bar top-edge coverage (~128), got {px_b:?}"
        );
        dev.destroy_bind_group(slug_bg);
        dev.destroy_bind_group(vp_bg);
        dev.destroy_render_pipeline(pipe);
        dev.destroy_texture_view(dst_view);
        dev.destroy_texture(dst);
        dev.destroy_texture_view(mask_view);
        dev.destroy_texture(mask_tex);
        dev.destroy_buffer(vb);
        dev.destroy_buffer(b_buf);
        dev.destroy_buffer(c_buf);
        dev.destroy_buffer(cc_buf);
        dev.destroy_buffer(vp_buf);
        dev.destroy_bind_slot_layout(slug_bgl);
        dev.destroy_bind_slot_layout(vp_bgl);
    }

    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}
