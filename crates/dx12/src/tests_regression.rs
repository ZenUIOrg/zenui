//! `zenui-dx12` 生命周期、屏障序、RAW SRV / 3D LUT 实绘、表面呈现与驱动版本回归测试。

use zenui_gpu::{
    AddressMode, AliasingBarrier, BindGroupDescriptor, BindSlotEntry, BindSlotResource,
    BindingSlotKind, BlendMode, BufferDescriptor, BufferUsages, ClearColor, ColorAttachment,
    ColorSpace, ColorTargetState, ColorWrites, CommandRecorder, Extent3d, FilterMode, GpuError,
    LiveResourceCounts, LoadOp, Origin3d, PresentParams, PrimitiveTopology, RectU32, RenderDevice,
    RenderPassDescriptor, RenderPipelineDescriptor, RenderSurface, SamplerDescriptor,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, StoreOp, SurfaceAlphaMode, SurfaceConfig, TargetOpacityClass,
    TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureDimension, TextureFormat,
    TextureUsages, TextureViewDescriptor, TransientFirstUseOp, TransientHeapClass,
    TransientResourceRole, VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
    WindowsColorMode,
};

use crate::tests::{
    create_vp_group0, f32s_to_bytes, load_dxil, make_vp_uniform_bytes, warp_device,
};
use crate::{Dx12Surface, PresentPlan};

#[test]
fn driver_version_raw_srv_16b_alignment_heap_guards_and_view_cast_rules() {
    let dev = warp_device();

    // `CheckInterfaceSupport(&IDXGIDevice::IID)` 必须读出真实非零驱动版本（非 0.0.0.0）。
    assert_ne!(
        dev.hardware_ids().driver_version,
        0,
        "IDXGIDevice::IID CheckInterfaceSupport must return non-zero driver version"
    );
    assert_ne!(dev.adapter_info().driver_info, "0.0.0.0");

    // 1. D3D12 UPLOAD/READBACK 固定态堆互斥用途校验。
    assert!(matches!(
        dev.create_buffer(&BufferDescriptor {
            label: Some("illegal upload copy_dst"),
            size: 64,
            usage: BufferUsages::MAP_WRITE | BufferUsages::COPY_DST,
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.create_buffer(&BufferDescriptor {
            label: Some("illegal readback copy_src"),
            size: 64,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_SRC,
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // `stage_upload_slice` 返回的内部 UPLOAD 环缓冲禁止作为 `write_buffer` 目标。
    let slice = dev
        .stage_upload_slice(16, &[1u8; 16])
        .expect("stage upload slice");
    assert!(matches!(
        dev.write_buffer(slice.buffer, 0, &[2u8; 16]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    dev.reset_upload_ring();

    // 2. RAW SRV (`ByteAddressBuffer`) 必须强制 16 字节 `D3D12_RAW_UAV_SRV_BYTE_ALIGNMENT` 偏移对齐。
    let raw_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("raw srv layout"),
            entries: &[StaticBindSlotEntry {
                binding: 0,
                visibility: ShaderStageFlags::FRAGMENT,
                kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
            }],
        })
        .expect("raw layout");
    let raw_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("raw storage buf"),
            size: 64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("raw buf");
    for bad_offset in [4u64, 8, 12] {
        assert!(
            matches!(
                dev.create_bind_group(&BindGroupDescriptor {
                    label: Some("misaligned raw bg"),
                    layout: raw_layout,
                    entries: &[BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: raw_buf,
                            offset: bad_offset,
                            size: Some(16),
                        },
                    }],
                }),
                Err(GpuError::InvalidDescriptor { .. })
            ),
            "RAW SRV offset {bad_offset} must be rejected"
        );
    }
    let ok_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("aligned 16B raw bg"),
            layout: raw_layout,
            entries: &[BindSlotEntry {
                binding: 0,
                resource: BindSlotResource::Buffer {
                    buffer: raw_buf,
                    offset: 16,
                    size: Some(16),
                },
            }],
        })
        .expect("16B-aligned RAW SRV must succeed");

    // 3. 非交换链常规纹理禁止跨 sRGB 视图格式重解释，深度纹理禁止 readback，2D 禁止多层数组。
    let bgra = dev
        .create_texture(&TextureDescriptor::d2(
            Some("bgra non-typeless"),
            8,
            8,
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        ))
        .expect("bgra");
    assert!(matches!(
        dev.create_texture_view(
            bgra,
            &TextureViewDescriptor {
                label: Some("illegal srgb cast"),
                format: Some(TextureFormat::Bgra8UnormSrgb),
                dimension: None,
            },
        ),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    let depth = dev
        .create_texture(&TextureDescriptor::d2(
            Some("depth no readback"),
            8,
            8,
            TextureFormat::Depth24Plus,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("depth");
    assert!(matches!(
        dev.readback_texture(depth, Extent3d::d2(8, 8), TextureFormat::Depth24Plus),
        Err(GpuError::UnsupportedFormat { .. })
    ));

    assert!(matches!(
        dev.create_texture(&TextureDescriptor {
            label: Some("unsupported 2d array"),
            dimension: TextureDimension::D2,
            size: Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 2,
            },
            mip_level_count: 1,
            sample_count: 1,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING,
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    dev.destroy_texture(depth);
    dev.destroy_texture(bgra);
    dev.destroy_bind_group(ok_bg);
    dev.destroy_buffer(raw_buf);
    dev.destroy_bind_slot_layout(raw_layout);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn destroy_before_submit_preserves_descriptors_fixup_barriers_and_uploads() {
    let dev = warp_device();
    assert!(dev.signal_and_wait_fence(5_000).expect("idle fence"));

    let (w, h) = (16u32, 16u32);
    let (vp_layout, vp_ubo, clip_tex, clip_view, vp_bg) =
        create_vp_group0(&dev, true, &make_vp_uniform_bytes(w, h, [0.0; 4]));

    let sprite_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("sprite group1"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: true },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Sampler,
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Sampler,
                },
            ],
        })
        .expect("sprite layout");
    let near = dev
        .create_sampler(&SamplerDescriptor {
            label: Some("near"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Nearest,
            min_filter: FilterMode::Nearest,
            mipmap_filter: FilterMode::Nearest,
        })
        .expect("near");
    let lin = dev
        .create_sampler(&SamplerDescriptor {
            label: Some("lin"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Nearest,
        })
        .expect("lin");

    let vs = load_dxil("sdf_sprite.vs_sprite.dxil");
    let ps = load_dxil("sdf_sprite.fs_sprite.dxil");
    let pipe = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("sdf_sprite"),
            bind_slot_layouts: &[vp_layout, sprite_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("sdf_sprite"),
                source: ShaderSourcePayload::DxilGraphics {
                    vertex: &vs,
                    fragment: Some(&ps),
                },
                vertex_entry: Some("vs_sprite"),
                fragment_entry: Some("fs_sprite"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: 80,
                step_mode: VertexStepMode::Instance,
                attributes: &[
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
                ],
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::Replace,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("sprite pipe");

    let make_solid_tex = |rgba: [u8; 4]| {
        let tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("solid"),
                4,
                4,
                TextureFormat::Rgba8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
            .expect("tex");
        let pixels: Vec<u8> = rgba.into_iter().cycle().take(4 * 4 * 4).collect();
        dev.write_texture_region(
            TextureCopyOrigin {
                texture: tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            &pixels,
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 16,
                rows_per_image: None,
            },
            Extent3d::d2(4, 4),
        )
        .expect("upload solid");
        let view = dev
            .create_texture_view(tex, &TextureViewDescriptor::default())
            .expect("view");
        (tex, view)
    };

    let (red_tex, red_view) = make_solid_tex([255, 0, 0, 255]);
    let (blue_tex, blue_view) = make_solid_tex([0, 0, 255, 255]);
    let red_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("red bg"),
            layout: sprite_layout,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::TextureView(red_view),
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Sampler(near),
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Sampler(lin),
                },
            ],
        })
        .expect("red bg");

    let inst_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("sprite inst"),
            size: 80,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        })
        .expect("inst");
    let inst_bytes = f32s_to_bytes(&[
        0.0, 0.0, 16.0, 0.0, // origin_axis_x
        0.0, 16.0, 0.0, 1.0, // axis_y, nearest, is_color=1.0
        0.0, 0.0, 1.0, 1.0, // uv_rect
        0.0, 0.0, 16.0, 16.0, // clip_rect
        1.0, 1.0, 1.0, 1.0, // color
    ]);
    dev.write_buffer(inst_buf, 0, &inst_bytes)
        .expect("write inst");

    let target = dev
        .create_texture(&TextureDescriptor::d2(
            Some("target"),
            w,
            h,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target");
    let target_view = dev
        .create_texture_view(target, &TextureViewDescriptor::default())
        .expect("target view");

    // 录制器开启且尚未 `submit()` 时立即销毁 `red_bg`/`red_tex`/`inst_buf` 并分配 `blue_bg`；
    // 延迟回收门禁必须阻断着色器可见描述符槽位复用，并保留 `red_tex`/`inst_buf` 的上传与修补屏障。
    let mut rec = dev.create_command_recorder(Some("destroy before submit"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("sprite pass"),
        color_attachments: &[ColorAttachment {
            view: target_view,
            load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.set_pipeline(pipe);
    rec.set_bind_slots(0, vp_bg, &[0]);
    rec.set_bind_slots(1, red_bg, &[]);
    rec.set_vertex_buffer(0, inst_buf, 0, None);
    rec.draw(0..4, 0..1);
    rec.end_render_pass();
    let cb = dev.finish_recorder(rec);

    // 在 `submit(cb)` 前销毁全部源资源并立刻创建 `blue_bg` 企图抢占原描述符槽位。
    dev.destroy_bind_group(red_bg);
    dev.destroy_texture_view(red_view);
    dev.destroy_texture(red_tex);
    dev.destroy_buffer(inst_buf);

    let blue_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("blue bg"),
            layout: sprite_layout,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::TextureView(blue_view),
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Sampler(near),
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Sampler(lin),
                },
            ],
        })
        .expect("blue bg");

    dev.submit(cb).expect("submit must succeed");
    let rb = dev
        .readback_texture(target, Extent3d::d2(w, h), TextureFormat::Rgba8Unorm)
        .expect("readback");
    let px = rb.pixel_4(8, 8).expect("center px");
    assert_eq!(
        px,
        [255, 0, 0, 255],
        "recorded draw must still sample red_tex without descriptor slot overwrite"
    );

    dev.destroy_bind_group(blue_bg);
    dev.destroy_texture_view(blue_view);
    dev.destroy_texture(blue_tex);
    dev.destroy_texture_view(target_view);
    dev.destroy_texture(target);
    dev.destroy_render_pipeline(pipe);
    dev.destroy_sampler(lin);
    dev.destroy_sampler(near);
    dev.destroy_bind_slot_layout(sprite_layout);
    dev.destroy_bind_group(vp_bg);
    dev.destroy_texture_view(clip_view);
    dev.destroy_texture(clip_tex);
    dev.destroy_buffer(vp_ubo);
    dev.destroy_bind_slot_layout(vp_layout);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn placed_heap_partial_copy_and_re_aliasing_still_enforce_clear_or_discard() {
    let dev = warp_device();
    let desc = TextureDescriptor::d2(
        Some("placed rt"),
        16,
        16,
        TextureFormat::Rgba8Unorm,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
    );
    let (t1, v1) = dev
        .acquire_transient_texture(TransientResourceRole::IsolationLayer, &desc)
        .expect("acquire t1");

    // 1. 局部 `copy_texture_region` 不得绕过 Placed 纹理首次 `LoadOp::Load` 拦截。
    let src = dev
        .create_texture(&TextureDescriptor::d2(
            Some("src 4x4"),
            4,
            4,
            TextureFormat::Rgba8Unorm,
            TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
        ))
        .expect("src");
    let mut rec = dev.create_command_recorder(Some("partial copy then load"));
    rec.copy_texture_region(
        TextureCopyOrigin {
            texture: src,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        TextureCopyOrigin {
            texture: t1,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        Extent3d::d2(1, 1),
    );
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("illegal load after partial copy"),
        color_attachments: &[ColorAttachment {
            view: v1,
            load_op: LoadOp::Load,
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.end_render_pass();
    let cb = dev.finish_recorder(rec);
    assert!(matches!(
        dev.submit(cb),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 2. 局部 `write_texture_region` + submit 同样不得绕过首次 `LoadOp::Load` 拦截。
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: t1,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        &[255, 0, 0, 255],
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 4,
            rows_per_image: None,
        },
        Extent3d::d2(1, 1),
    )
    .expect("stage partial upload");
    let mut rec = dev.create_command_recorder(Some("load after write_texture_region"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("illegal load after upload"),
        color_attachments: &[ColorAttachment {
            view: v1,
            load_op: LoadOp::Load,
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.end_render_pass();
    let cb = dev.finish_recorder(rec);
    assert!(matches!(
        dev.submit(cb),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 3. 合法 `LoadOp::Clear` 后 `t1` 已初始化；随后重发 `aliasing_barrier(Clear)` 必须重新启用 `LoadOp::Load` 拦截。
    let mut rec = dev.create_command_recorder(Some("init clear"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("clear"),
        color_attachments: &[ColorAttachment {
            view: v1,
            load_op: LoadOp::Clear(ClearColor {
                r: 0.0,
                g: 1.0,
                b: 0.0,
                a: 1.0,
            }),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.end_render_pass();
    dev.submit(dev.finish_recorder(rec)).expect("clear ok");

    let mut rec = dev.create_command_recorder(Some("re-alias clear then illegal load"));
    rec.aliasing_barrier(&[AliasingBarrier {
        before: None,
        after: t1,
        heap_class: TransientHeapClass::RtDsTexturesOnly,
        first_use: TransientFirstUseOp::Clear,
    }]);
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("illegal load after re-alias"),
        color_attachments: &[ColorAttachment {
            view: v1,
            load_op: LoadOp::Load,
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.end_render_pass();
    assert!(matches!(
        dev.submit(dev.finish_recorder(rec)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 合法 `aliasing_barrier(Clear)` + `LoadOp::Clear` 必须成功，且释放复用后保留末态与正常读回。
    let mut rec = dev.create_command_recorder(Some("re-alias clear then clear"));
    rec.aliasing_barrier(&[AliasingBarrier {
        before: None,
        after: t1,
        heap_class: TransientHeapClass::RtDsTexturesOnly,
        first_use: TransientFirstUseOp::Clear,
    }]);
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("valid clear after re-alias"),
        color_attachments: &[ColorAttachment {
            view: v1,
            load_op: LoadOp::Clear(ClearColor {
                r: 0.0,
                g: 0.0,
                b: 1.0,
                a: 1.0,
            }),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.end_render_pass();
    dev.submit(dev.finish_recorder(rec))
        .expect("re-alias clear ok");

    let rb = dev
        .readback_texture(t1, Extent3d::d2(16, 16), TextureFormat::Rgba8Unorm)
        .expect("readback t1");
    assert_eq!(rb.pixel_4(4, 4), Some([0, 0, 255, 255]));

    dev.release_transient_texture(t1, v1);
    dev.destroy_texture(src);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn sparse_strips_raw_srv_offset16_and_shadow_blur_3d_lut_draw_exact_pixels() {
    let dev = warp_device();
    let (w, h) = (32u32, 32u32);
    let (vp_layout, vp_ubo, clip_tex, clip_view, vp_bg) =
        create_vp_group0(&dev, true, &make_vp_uniform_bytes(w, h, [0.0; 4]));

    // 1. `sparse_strips_main` 使用 offset=16 的 `ByteAddressBuffer` RAW SRV 绘制纯色条带并验证像素。
    let ss_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("sparse_strips group1"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 4 },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: false },
                },
                StaticBindSlotEntry {
                    binding: 3,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
                },
            ],
        })
        .expect("ss layout");

    let alphas_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("ss alphas"),
            size: 16,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("alphas");
    // 前 16B 填充哨兵 0，offset=16 处写入绿色 [0.0, 1.0, 0.25, 1.0]，验证 `FirstElement = 16 / 4 = 4` 精确生效。
    let paints_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("ss paints"),
            size: 32,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("paints");
    let paints_bytes = f32s_to_bytes(&[0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.25, 1.0]);
    dev.write_buffer(paints_buf, 0, &paints_bytes)
        .expect("write paints");

    let grad_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("grad lut"),
            1,
            1,
            TextureFormat::Rgba16Float,
            TextureUsages::TEXTURE_BINDING,
        ))
        .expect("grad");
    let grad_view = dev
        .create_texture_view(grad_tex, &TextureViewDescriptor::default())
        .expect("grad view");
    let clip_slots_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("clip slots"),
            size: 32,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("clip slots");

    let ss_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("ss bg"),
            layout: ss_layout,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer: alphas_buf,
                        offset: 0,
                        size: Some(16),
                    },
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Buffer {
                        buffer: paints_buf,
                        offset: 16,
                        size: Some(16),
                    },
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::TextureView(grad_view),
                },
                BindSlotEntry {
                    binding: 3,
                    resource: BindSlotResource::Buffer {
                        buffer: clip_slots_buf,
                        offset: 0,
                        size: Some(32),
                    },
                },
            ],
        })
        .expect("ss bg");

    let ss_vs = load_dxil("sparse_strips_main.vs_sparse_strip.dxil");
    let ss_ps = load_dxil("sparse_strips_main.fs_sparse_strip.dxil");
    let ss_pipe = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("sparse_strips_main"),
            bind_slot_layouts: &[vp_layout, ss_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("sparse_strips_main"),
                source: ShaderSourcePayload::DxilGraphics {
                    vertex: &ss_vs,
                    fragment: Some(&ss_ps),
                },
                vertex_entry: Some("vs_sparse_strip"),
                fragment_entry: Some("fs_sparse_strip"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: 24,
                step_mode: VertexStepMode::Instance,
                attributes: &[
                    VertexAttribute {
                        format: VertexFormat::Uint32x4,
                        offset: 0,
                        shader_location: 0,
                    },
                    VertexAttribute {
                        format: VertexFormat::Uint32x2,
                        offset: 16,
                        shader_location: 1,
                    },
                ],
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::Replace,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("ss pipe");

    // 构造 16x16 实心条带，kind=SS_PAINT_SOLID_F32(1), pidx=0, flags=SS_FLAG_DENSE(1)。
    let strip_words: [u32; 6] = [
        (4u32) | (4u32 << 16),
        (16u32) | (16u32 << 16),
        0,
        1u32 << 28,
        1u32 << 16,
        0,
    ];
    let mut strip_bytes = Vec::with_capacity(24);
    for w32 in strip_words {
        strip_bytes.extend_from_slice(&w32.to_le_bytes());
    }
    let strip_vb = dev
        .create_buffer(&BufferDescriptor {
            label: Some("strip vb"),
            size: 24,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        })
        .expect("strip vb");
    dev.write_buffer(strip_vb, 0, &strip_bytes)
        .expect("write strip vb");

    let target = dev
        .create_texture(&TextureDescriptor::d2(
            Some("ss target"),
            w,
            h,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target");
    let target_view = dev
        .create_texture_view(target, &TextureViewDescriptor::default())
        .expect("target view");

    let mut rec = dev.create_command_recorder(Some("draw sparse_strips_main"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("ss pass"),
        color_attachments: &[ColorAttachment {
            view: target_view,
            load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.set_pipeline(ss_pipe);
    rec.set_bind_slots(0, vp_bg, &[0]);
    rec.set_bind_slots(1, ss_bg, &[]);
    rec.set_vertex_buffer(0, strip_vb, 0, None);
    rec.draw(0..4, 0..1);
    rec.end_render_pass();
    dev.submit(dev.finish_recorder(rec)).expect("submit ss");

    // 穿插 `timeout_ms = 0` 轮询验证零超时不留下陈旧事件信号，随后正常读回精确像素。
    let _ = dev.signal_and_wait_fence(0).expect("zero timeout poll");
    assert!(dev.signal_and_wait_fence(5_000).expect("full wait"));

    let rb = dev
        .readback_texture(target, Extent3d::d2(w, h), TextureFormat::Rgba8Unorm)
        .expect("readback ss");
    assert_eq!(rb.pixel_4(10, 10), Some([0, 255, 64, 255]));
    assert_eq!(rb.pixel_4(0, 0), Some([0, 0, 0, 0]));

    // 2. `sdf_shadow_blur_lut` 实绘 3D `R16Float` LUT：仅启用左上角圆角并对比 0.25f16 vs 0.0f16 LUT，
    // 验证精确差值约 0.25 * 255 ≈ 64（非重言式证明 3D R16Float SRV 与线性采样器实机生效）。
    let lut_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("shadow lut group1"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture3d { filterable: true },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Sampler,
                },
            ],
        })
        .expect("lut layout");
    let lut_tex = dev
        .create_texture(&TextureDescriptor {
            label: Some("3d r16f lut"),
            dimension: TextureDimension::D3,
            size: Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 4,
            },
            mip_level_count: 1,
            sample_count: 1,
            format: TextureFormat::R16Float,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        })
        .expect("lut tex");
    let upload_uniform_f16_lut = |f16_bits: u16| {
        let b = f16_bits.to_le_bytes();
        let mut lut_bytes = Vec::with_capacity(4 * 4 * 4 * 2);
        for _ in 0..(4 * 4 * 4) {
            lut_bytes.extend_from_slice(&b);
        }
        dev.write_texture_region(
            TextureCopyOrigin {
                texture: lut_tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            &lut_bytes,
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 8,
                rows_per_image: Some(4),
            },
            Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 4,
            },
        )
        .expect("upload 3d lut");
    };
    upload_uniform_f16_lut(0x3400); // 0.25 in IEEE 754 binary16
    let lut_view = dev
        .create_texture_view(lut_tex, &TextureViewDescriptor::default())
        .expect("lut view");
    let lin = dev
        .create_sampler(&SamplerDescriptor {
            label: Some("lut lin"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Nearest,
        })
        .expect("lin");
    let lut_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("lut bg"),
            layout: lut_layout,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::TextureView(lut_view),
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Sampler(lin),
                },
            ],
        })
        .expect("lut bg");

    let sh_vs = load_dxil("sdf_shadow_blur_lut.vs_shadow.dxil");
    let sh_ps = load_dxil("sdf_shadow_blur_lut.fs_shadow_blur.dxil");
    let sh_pipe = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("sdf_shadow_blur_lut"),
            bind_slot_layouts: &[vp_layout, lut_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("sdf_shadow_blur_lut"),
                source: ShaderSourcePayload::DxilGraphics {
                    vertex: &sh_vs,
                    fragment: Some(&sh_ps),
                },
                vertex_entry: Some("vs_shadow"),
                fragment_entry: Some("fs_shadow_blur"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: 112,
                step_mode: VertexStepMode::Instance,
                attributes: &[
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
                        format: VertexFormat::Float32x4,
                        offset: 96,
                        shader_location: 6,
                    },
                ],
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::Replace,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("shadow blur pipe");

    let sh_vb = dev
        .create_buffer(&BufferDescriptor {
            label: Some("shadow vb"),
            size: 112,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        })
        .expect("sh vb");
    let sh_bytes = f32s_to_bytes(&[
        6.0, 6.0, 26.0, 26.0, // shadow_bounds
        0.0, 0.0, 32.0, 32.0, // clip_rect
        0.0, 0.0, 0.0, 0.0, // cutout_bounds (empty so full shadow visible)
        0.0, 0.0, 0.0, 0.0, // cutout_radii
        1.0, 1.0, 1.0, 1.0, // white shadow color
        2.0, 6.0, 0.0, 0.0, // sigma=2.0, pad=6.0, outer
        4.0, 0.0, 0.0, 0.0, // 仅左上角 r/sigma = 2.0 <= 4.0 采样 3D R16Float LUT
    ]);
    dev.write_buffer(sh_vb, 0, &sh_bytes).expect("write sh vb");

    let render_shadow_sample = || -> [u8; 4] {
        let mut rec = dev.create_command_recorder(Some("draw shadow 3d lut"));
        rec.begin_render_pass(&RenderPassDescriptor {
            label: Some("shadow pass"),
            color_attachments: &[ColorAttachment {
                view: target_view,
                load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
                store_op: StoreOp::Store,
            }],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::OpaqueScanout,
        });
        rec.set_pipeline(sh_pipe);
        rec.set_bind_slots(0, vp_bg, &[0]);
        rec.set_bind_slots(1, lut_bg, &[]);
        rec.set_vertex_buffer(0, sh_vb, 0, None);
        rec.draw(0..4, 0..1);
        rec.end_render_pass();
        dev.submit(dev.finish_recorder(rec)).expect("submit shadow");
        let rb_sh = dev
            .readback_texture(target, Extent3d::d2(w, h), TextureFormat::Rgba8Unorm)
            .expect("readback shadow");
        rb_sh.pixel_4(10, 10).expect("shadow sample")
    };

    let px_lut_quarter = render_shadow_sample();
    upload_uniform_f16_lut(0x0000); // 0.0 in IEEE 754 binary16
    let px_lut_zero = render_shadow_sample();
    let delta = i32::from(px_lut_zero[3]) - i32::from(px_lut_quarter[3]);
    assert!(
        (60..=68).contains(&delta),
        "3D R16Float LUT delta between 0.0 and 0.25 must be ~64 LSB, got zero={px_lut_zero:?}, quarter={px_lut_quarter:?} (delta={delta})"
    );

    dev.destroy_buffer(sh_vb);
    dev.destroy_render_pipeline(sh_pipe);
    dev.destroy_bind_group(lut_bg);
    dev.destroy_sampler(lin);
    dev.destroy_texture_view(lut_view);
    dev.destroy_texture(lut_tex);
    dev.destroy_bind_slot_layout(lut_layout);
    dev.destroy_texture_view(target_view);
    dev.destroy_texture(target);
    dev.destroy_buffer(strip_vb);
    dev.destroy_render_pipeline(ss_pipe);
    dev.destroy_bind_group(ss_bg);
    dev.destroy_buffer(clip_slots_buf);
    dev.destroy_texture_view(grad_view);
    dev.destroy_texture(grad_tex);
    dev.destroy_buffer(paints_buf);
    dev.destroy_buffer(alphas_buf);
    dev.destroy_bind_slot_layout(ss_layout);
    dev.destroy_bind_group(vp_bg);
    dev.destroy_texture_view(clip_view);
    dev.destroy_texture(clip_tex);
    dev.destroy_buffer(vp_ubo);
    dev.destroy_bind_slot_layout(vp_layout);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn surface_composition_configure_rollback_and_full_then_partial_present() {
    let dev = warp_device();
    let cfg = SurfaceConfig::legacy_srgb8(64, 64);
    let Ok(mut surface) = Dx12Surface::create_for_composition(&dev, cfg) else {
        // 无桌面合成器（如纯会话 0 runner）跳过 DXGI 合成交换链测试，不伪造通过。
        return;
    };

    // 1. 尝试非法 `PqBt2020`（Sdr 模式）必须被拒绝，且 `configure` 事务回滚后表面后备缓冲仍可正常获取。
    let mut bad_cfg = cfg;
    bad_cfg.color_space = ColorSpace::PqBt2020;
    bad_cfg.format = TextureFormat::Rgb10a2Unorm;
    bad_cfg.windows_color_mode = WindowsColorMode::Sdr;
    assert!(matches!(
        surface.configure(&dev, bad_cfg),
        Err(GpuError::UnsupportedFeature { .. })
    ));
    let mut bad_alpha = cfg;
    bad_alpha.alpha_mode = SurfaceAlphaMode::PreMultiplied;
    assert!(matches!(
        surface.configure(&dev, bad_alpha),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 2. 合法缩放配置。
    let mut resized = cfg;
    resized.width = 96;
    resized.height = 80;
    surface.configure(&dev, resized).expect("resize surface");
    assert_eq!(surface.config().width, 96);
    assert_eq!(surface.config().height, 80);

    // 3. 先测未呈现 `Dx12SurfaceFrame::drop` 恢复 `PRESENT` 状态（无头 CI 同样可完整执行）。
    let f_dropped = surface
        .acquire_next_frame()
        .into_frame()
        .expect("acquire frame to drop");
    let (_, drop_view) = surface.frame_handles(&f_dropped);
    let mut rec = dev.create_command_recorder(Some("render unpresented backbuffer"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("unpresented clear"),
        color_attachments: &[ColorAttachment {
            view: drop_view,
            load_op: LoadOp::Clear(ClearColor::BLACK),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.end_render_pass();
    dev.submit(dev.finish_recorder(rec))
        .expect("submit unpresented");
    drop(f_dropped);

    // 4. 验证 `Dx12Surface: Send`、超越 `max_latency` 次数的幂等 `wait_for_frame_latency`、
    // 越界 `sync_interval > 4` 拒收不漏许可，以及单次非阻塞 `Present1(0, DXGI_PRESENT_DO_NOT_WAIT)`
    //（不填满未挂载合成交换链的 3 缓冲队列，避免在无 DComp 消费端的无头 CI 上阻塞于孤儿翻转队列）。
    fn assert_send<T: Send>() {}
    assert_send::<Dx12Surface>();
    let full_params = |sync_interval| PresentParams {
        dirty_rects: &[],
        sync_interval,
    };
    for i in 0..=resized.buffer_count {
        let timeout = if i == 0 { 50 } else { 0 };
        assert!(
            surface
                .wait_for_frame_latency(timeout)
                .expect("idempotent wait")
        );
    }
    let f_bad_sync = surface.acquire_next_frame().into_frame().expect("bad sync");
    assert!(matches!(
        surface.present(f_bad_sync, full_params(5)),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(
        surface
            .wait_for_frame_latency(0)
            .expect("permit survives invalid sync_interval")
    );
    let f_sync0 = surface.acquire_next_frame().into_frame().expect("sync0");
    surface
        .present(f_sync0, full_params(0))
        .expect("sync0 present");
    assert!(!surface.damage_tracker().is_fully_warmed());

    // 5. 仅在存在硬件显示适配器且活跃 DWM 合成器时钟可触发时执行多帧 `sync_interval == 1` 全帧预热 +
    // `PresentPlan::Partial` 实机 `Present1(1, 0, pDirtyRects)`（含外部 `wait_for_frame_latency` 无双重扣减校验）；
    // 无头 CI VM 无 DComp 视觉树与物理显示器 VBlank，状态机全路径已由 `present_state::tests` 完整覆盖。
    let has_active_desktop_dwm = zenui_gpu::RenderBackend::create_headless_device(
        &crate::Dx12Backend::default(),
        &zenui_gpu::DeviceRequest::default(),
    )
    .is_ok_and(|hw| !hw.adapter_info().fallback)
        && crate::CompositorClock::new().wait(100) == crate::ClockWaitOutcome::CompositorTick;
    if has_active_desktop_dwm {
        let mut active = true;
        for _ in 0..resized.buffer_count {
            let _ = surface.wait_for_frame_latency(200).expect("pre-wait");
            let seq = surface.damage_tracker().present_seq();
            let f = surface.acquire_next_frame().into_frame().expect("warmup");
            surface.present(f, full_params(1)).expect("warmup present");
            if surface.damage_tracker().present_seq() == seq {
                assert!(!surface.damage_tracker().uncommitted_dirty().is_empty());
                active = false;
                break;
            }
        }
        if active {
            assert!(surface.damage_tracker().is_fully_warmed());
            let d1 = [RectU32::new(8, 8, 16, 16)];
            let probe = surface.acquire_next_frame().into_frame().expect("probe");
            assert_eq!(
                surface.plan_frame_present(&probe, &d1, 1),
                PresentPlan::FullFrame
            );
            let seq = surface.damage_tracker().present_seq();
            surface
                .present_with_damage(probe, &d1, &[], 1)
                .expect("post-warmup present");
            active = surface.damage_tracker().present_seq() > seq;
        }
        for i in 1..resized.buffer_count {
            if !active {
                break;
            }
            let d = [RectU32::new(8 + i * 2, 8, 16, 16)];
            let f = surface.acquire_next_frame().into_frame().expect("acquire");
            let r_cur = match surface.plan_frame_present(&f, &d, 1) {
                PresentPlan::FullFrame => Vec::new(),
                PresentPlan::Partial { dirty_rects } => dirty_rects,
                PresentPlan::SkipEmpty => unreachable!("non-empty rect cannot skip"),
            };
            let seq = surface.damage_tracker().present_seq();
            surface
                .present_with_damage(f, &d, &r_cur, 1)
                .expect("ring fill present");
            active = surface.damage_tracker().present_seq() > seq;
        }
        if active {
            let f_partial = surface.acquire_next_frame().into_frame().expect("partial");
            let d_final = [RectU32::new(32, 32, 12, 12)];
            match surface.plan_frame_present(&f_partial, &d_final, 1) {
                PresentPlan::Partial { dirty_rects } => {
                    assert!(!dirty_rects.is_empty());
                    surface
                        .present_with_damage(f_partial, &d_final, &dirty_rects, 1)
                        .expect("partial present_with_damage");
                }
                other => panic!("expected PresentPlan::Partial, got {other:?}"),
            }
        }
    }

    drop(surface);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn depth_texture_copies_and_orphaned_views_rejected_and_upload_ring_reset_defers_while_recording() {
    let dev = warp_device();
    assert!(dev.signal_and_wait_fence(5_000).expect("idle"));

    // 1. 深度纹理禁止走 `copy_texture_region` 与 `copy_texture_to_buffer`。
    let d1 = dev
        .create_texture(&TextureDescriptor::d2(
            Some("depth src"),
            8,
            8,
            TextureFormat::Depth24Plus,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("d1");
    let d2 = dev
        .create_texture(&TextureDescriptor::d2(
            Some("depth dst"),
            8,
            8,
            TextureFormat::Depth24Plus,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST,
        ))
        .expect("d2");
    let rb_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("depth rb buf"),
            size: 4096,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        })
        .expect("rb buf");

    let mut rec = dev.create_command_recorder(Some("depth copy region"));
    rec.copy_texture_region(
        TextureCopyOrigin {
            texture: d1,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        TextureCopyOrigin {
            texture: d2,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        Extent3d::d2(8, 8),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(rec)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    let mut rec = dev.create_command_recorder(Some("depth copy to buffer"));
    rec.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: d1,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        rb_buf,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: None,
        },
        Extent3d::d2(8, 8),
    );
    assert!(matches!(
        dev.submit(dev.finish_recorder(rec)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 2. 已销毁底层纹理的孤儿 `TextureViewId` 在 `create_bind_group` 与 `clear_resource` 均快速拒收。
    let orphan_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("orphan"),
            8,
            8,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        ))
        .expect("orphan tex");
    let orphan_view = dev
        .create_texture_view(orphan_tex, &TextureViewDescriptor::default())
        .expect("orphan view");
    dev.destroy_texture(orphan_tex);
    let tex_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("orphan tex layout"),
            entries: &[StaticBindSlotEntry {
                binding: 0,
                visibility: ShaderStageFlags::FRAGMENT,
                kind: BindingSlotKind::Texture2d { filterable: false },
            }],
        })
        .expect("tex layout");
    assert!(matches!(
        dev.create_bind_group(&BindGroupDescriptor {
            label: Some("orphan bg"),
            layout: tex_layout,
            entries: &[BindSlotEntry {
                binding: 0,
                resource: BindSlotResource::TextureView(orphan_view),
            }],
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let mut rec = dev.create_command_recorder(Some("clear orphan"));
    rec.clear_resource(orphan_view, ClearColor::BLACK);
    assert!(matches!(
        dev.submit(dev.finish_recorder(rec)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 3. 开启未提交录制器期间调用 `reset_upload_ring()` + 再次 `stage_upload_slice` 不得覆写旧录制器引用的上传块。
    let slice_a = dev
        .stage_upload_slice(256, &make_vp_uniform_bytes(16, 16, [1.0, 0.0, 0.0, 1.0]))
        .expect("stage a");
    let dummy_clip = dev
        .create_texture(&TextureDescriptor::d2(
            Some("clip"),
            1,
            1,
            TextureFormat::R8Unorm,
            TextureUsages::TEXTURE_BINDING,
        ))
        .expect("clip");
    let dummy_clip_view = dev
        .create_texture_view(dummy_clip, &TextureViewDescriptor::default())
        .expect("clip view");
    let vp_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("vp"),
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
            ],
        })
        .expect("vp layout");
    let bg_a = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("bg a"),
            layout: vp_layout,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer: slice_a.buffer,
                        offset: slice_a.offset,
                        size: Some(80),
                    },
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::TextureView(dummy_clip_view),
                },
            ],
        })
        .expect("bg a");
    let vs = load_dxil("sdf_clear.vs_clear.dxil");
    let ps = load_dxil("sdf_clear.fs_clear.dxil");
    let clear_pipe = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("clear pipe"),
            bind_slot_layouts: &[vp_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("clear"),
                source: ShaderSourcePayload::DxilGraphics {
                    vertex: &vs,
                    fragment: Some(&ps),
                },
                vertex_entry: Some("vs_clear"),
                fragment_entry: Some("fs_clear"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &[],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::Replace,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("clear pipe");
    let target = dev
        .create_texture(&TextureDescriptor::d2(
            Some("target"),
            16,
            16,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target");
    let target_view = dev
        .create_texture_view(target, &TextureViewDescriptor::default())
        .expect("target view");

    let mut rec = dev.create_command_recorder(Some("uses slice_a"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("clear a"),
        color_attachments: &[ColorAttachment {
            view: target_view,
            load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.set_pipeline(clear_pipe);
    rec.set_bind_slots(0, bg_a, &[0]);
    rec.draw(0..4, 0..1);
    rec.end_render_pass();
    let cb = dev.finish_recorder(rec);

    // `cb` 尚未提交时重置上传环并立刻用蓝色覆写新一轮 `stage_upload_slice`：旧块不得被复用覆写。
    dev.reset_upload_ring();
    let _slice_b = dev
        .stage_upload_slice(256, &make_vp_uniform_bytes(16, 16, [0.0, 0.0, 1.0, 1.0]))
        .expect("stage b");

    dev.submit(cb).expect("submit cb");
    let rb = dev
        .readback_texture(target, Extent3d::d2(16, 16), TextureFormat::Rgba8Unorm)
        .expect("readback");
    assert_eq!(
        rb.pixel_4(8, 8),
        Some([255, 0, 0, 255]),
        "reset_upload_ring while recorder is unsubmitted must not overwrite staged data"
    );

    dev.reset_upload_ring();
    dev.destroy_texture_view(target_view);
    dev.destroy_texture(target);
    dev.destroy_render_pipeline(clear_pipe);
    dev.destroy_bind_group(bg_a);
    dev.destroy_bind_slot_layout(vp_layout);
    dev.destroy_texture_view(dummy_clip_view);
    dev.destroy_texture(dummy_clip);
    dev.destroy_bind_slot_layout(tex_layout);
    dev.destroy_texture_view(orphan_view);
    dev.destroy_buffer(rb_buf);
    dev.destroy_texture(d2);
    dev.destroy_texture(d1);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}
