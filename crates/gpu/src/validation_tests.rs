//! `zenui-gpu` 跨后端单一真源校验契约单测（无 GPU 依赖，Windows/Linux/macOS 全平台无条件执行）。

use crate::{
    BindSlotLayoutId, BindingSlotKind, BlendMode, BufferBindingLimits, BufferCopyValidation,
    BufferDescriptor, BufferId, BufferUsages, ColorTargetState, ColorWrites, CompareFunction,
    ComputePipelineDescriptor, DepthStencilState, DynamicUboSpec, Extent3d, IndexFormat, Origin3d,
    PrimitiveTopology, RectU32, RenderPipelineDescriptor, RenderPipelineLimits,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, StaticBindSlotEntry,
    TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureDimension, TextureFormat,
    TextureId, TextureUsages, TextureViewDescriptor, ValidatedTexMeta, VertexAttribute,
    VertexBufferLayout, VertexFormat, VertexStepMode, ViewportRect, canonicalize_bind_slot_layout,
    mip_extent, validate_buffer_binding, validate_buffer_descriptor,
    validate_compute_pipeline_common, validate_copy_buffer_to_buffer, validate_copy_texture_region,
    validate_copy_texture_to_buffer, validate_draw_indexed_bounds, validate_draw_ranges,
    validate_dynamic_offsets, validate_index_buffer_binding, validate_readback_buffer,
    validate_readback_texture, validate_render_pipeline_common, validate_root_constants_write,
    validate_scissor_rect, validate_stage_upload_slice, validate_texture_descriptor,
    validate_texture_view_descriptor, validate_vertex_buffer_binding, validate_viewport,
    validate_write_buffer, validate_write_texture_region,
};

fn meta_2d(w: u32, h: u32, fmt: TextureFormat, usage: TextureUsages) -> ValidatedTexMeta {
    ValidatedTexMeta {
        size: Extent3d::d2(w, h),
        format: fmt,
        dimension: TextureDimension::D2,
        usage,
        mip_levels: 1,
    }
}

fn meta_3d(w: u32, h: u32, d: u32, fmt: TextureFormat, usage: TextureUsages) -> ValidatedTexMeta {
    ValidatedTexMeta {
        size: Extent3d::d3(w, h, d),
        format: fmt,
        dimension: TextureDimension::D3,
        usage,
        mip_levels: 1,
    }
}

#[test]
fn buffer_and_upload_validators_enforce_alignment_usage_and_limits() {
    let max_buf = 256 * 1024 * 1024;
    assert!(
        validate_buffer_descriptor(
            &BufferDescriptor {
                label: None,
                size: 0,
                usage: BufferUsages::COPY_DST,
            },
            max_buf
        )
        .is_err()
    );
    assert!(
        validate_buffer_descriptor(
            &BufferDescriptor {
                label: None,
                size: 16,
                usage: BufferUsages::EMPTY,
            },
            max_buf
        )
        .is_err()
    );
    assert!(
        validate_buffer_descriptor(
            &BufferDescriptor {
                label: None,
                size: u64::MAX,
                usage: BufferUsages::COPY_DST,
            },
            max_buf
        )
        .is_err()
    );
    assert!(
        validate_buffer_descriptor(
            &BufferDescriptor {
                label: None,
                size: 64,
                usage: BufferUsages::MAP_READ | BufferUsages::MAP_WRITE,
            },
            max_buf
        )
        .is_err()
    );

    // write_buffer: 必须具备 COPY_DST（仅 MAP_WRITE 拒收），且空写之前须先校验 4 字节对齐
    assert!(validate_write_buffer(64, BufferUsages::MAP_WRITE, 0, 4).is_err());
    assert!(validate_write_buffer(64, BufferUsages::COPY_DST, 2, 4).is_err());
    assert!(validate_write_buffer(64, BufferUsages::COPY_DST, 0, 3).is_err());
    assert!(validate_write_buffer(64, BufferUsages::COPY_DST, 2, 0).is_err());
    assert!(validate_write_buffer(64, BufferUsages::COPY_DST, 4, 0).expect("valid empty write"));
    assert!(!validate_write_buffer(64, BufferUsages::COPY_DST, 4, 8).expect("valid write"));

    assert!(validate_readback_buffer(64, BufferUsages::COPY_DST, 0, 4).is_err());
    assert!(validate_readback_buffer(64, BufferUsages::COPY_SRC, 2, 4).is_err());
    assert_eq!(
        validate_readback_buffer(64, BufferUsages::COPY_SRC, 4, 16).expect("readback"),
        16
    );

    assert!(validate_stage_upload_slice(0, 16, max_buf).is_err());
    assert_eq!(validate_stage_upload_slice(1, 5, max_buf).unwrap(), 8);
    assert_eq!(validate_stage_upload_slice(256, 5, max_buf).unwrap(), 256);

    let b1 = BufferId::from_raw(1).unwrap();
    let b2 = BufferId::from_raw(2).unwrap();
    assert!(
        validate_copy_buffer_to_buffer(&BufferCopyValidation {
            src: b1,
            src_size: 64,
            src_usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            src_offset: 0,
            dst: b1,
            dst_size: 64,
            dst_usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            dst_offset: 16,
            size: 16,
        })
        .is_err()
    );
    assert!(
        validate_copy_buffer_to_buffer(&BufferCopyValidation {
            src: b1,
            src_size: 64,
            src_usage: BufferUsages::COPY_SRC,
            src_offset: 2,
            dst: b2,
            dst_size: 64,
            dst_usage: BufferUsages::COPY_DST,
            dst_offset: 0,
            size: 0,
        })
        .is_err()
    );
    assert!(
        validate_copy_buffer_to_buffer(&BufferCopyValidation {
            src: b1,
            src_size: 64,
            src_usage: BufferUsages::COPY_SRC,
            src_offset: 4,
            dst: b2,
            dst_size: 64,
            dst_usage: BufferUsages::COPY_DST,
            dst_offset: 8,
            size: 0,
        })
        .expect("valid zero buffer copy")
    );
}

#[test]
fn texture_and_transfer_validators_match_cross_backend_contract() {
    let mut bad_tex = TextureDescriptor::d2(
        None,
        4,
        4,
        TextureFormat::Rgba8Unorm,
        TextureUsages::COPY_DST,
    );
    bad_tex.sample_count = 4;
    assert!(validate_texture_descriptor(&bad_tex, 16_384, 2_048).is_err());

    let mut bad_mips = TextureDescriptor::d2(
        None,
        4,
        4,
        TextureFormat::Rgba8Unorm,
        TextureUsages::COPY_DST,
    );
    bad_mips.mip_level_count = 4; // max for 4x4 is 3
    assert!(validate_texture_descriptor(&bad_mips, 16_384, 2_048).is_err());

    let mut bad_srgb_storage = TextureDescriptor::d2(
        None,
        4,
        4,
        TextureFormat::Bgra8UnormSrgb,
        TextureUsages::STORAGE_BINDING,
    );
    assert!(validate_texture_descriptor(&bad_srgb_storage, 16_384, 2_048).is_err());
    bad_srgb_storage.format = TextureFormat::Depth32Float;
    bad_srgb_storage.dimension = TextureDimension::D3;
    assert!(validate_texture_descriptor(&bad_srgb_storage, 16_384, 2_048).is_err());

    let t1 = TextureId::from_raw(1).unwrap();
    let t2 = TextureId::from_raw(2).unwrap();
    let m2d = meta_2d(
        4,
        4,
        TextureFormat::Rgba8Unorm,
        TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
    );
    let m3d = meta_3d(
        4,
        4,
        4,
        TextureFormat::Rgba8Unorm,
        TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
    );

    assert!(
        validate_texture_view_descriptor(
            &m2d,
            &TextureViewDescriptor {
                label: None,
                format: Some(TextureFormat::Bgra8Unorm),
                dimension: None,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        validate_texture_view_descriptor(
            &m2d,
            &TextureViewDescriptor {
                label: None,
                format: None,
                dimension: Some(TextureDimension::D3),
                ..Default::default()
            }
        )
        .is_err()
    );

    // Mip 切片视图校验：覆盖默认全链、单层切片、越界与零级数拒绝
    let m2d_mips = ValidatedTexMeta {
        size: Extent3d::d2(8, 4),
        format: TextureFormat::Rgba8Unorm,
        dimension: TextureDimension::D2,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
        mip_levels: 4,
    };
    assert_eq!(
        validate_texture_view_descriptor(&m2d_mips, &TextureViewDescriptor::default()).unwrap(),
        (TextureFormat::Rgba8Unorm, TextureDimension::D2, 0, 4)
    );
    assert_eq!(
        validate_texture_view_descriptor(
            &m2d_mips,
            &TextureViewDescriptor {
                base_mip_level: 1,
                mip_level_count: Some(1),
                ..Default::default()
            }
        )
        .unwrap(),
        (TextureFormat::Rgba8Unorm, TextureDimension::D2, 1, 1)
    );
    assert_eq!(
        validate_texture_view_descriptor(
            &m2d_mips,
            &TextureViewDescriptor {
                base_mip_level: 2,
                mip_level_count: None,
                ..Default::default()
            }
        )
        .unwrap(),
        (TextureFormat::Rgba8Unorm, TextureDimension::D2, 2, 2)
    );
    assert!(
        validate_texture_view_descriptor(
            &m2d_mips,
            &TextureViewDescriptor {
                base_mip_level: 4,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        validate_texture_view_descriptor(
            &m2d_mips,
            &TextureViewDescriptor {
                base_mip_level: 0,
                mip_level_count: Some(0),
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(
        validate_texture_view_descriptor(
            &m2d_mips,
            &TextureViewDescriptor {
                base_mip_level: 2,
                mip_level_count: Some(3),
                ..Default::default()
            }
        )
        .is_err()
    );
    assert_eq!(mip_extent(&m2d_mips, 1), Extent3d::d2(4, 2));
    assert_eq!(mip_extent(&m2d_mips, 2), Extent3d::d2(2, 1));
    assert_eq!(mip_extent(&m2d_mips, 3), Extent3d::d2(1, 1));

    // 同纹理 2D 自拷贝与 D2<->D3 跨维必须拒收；3D 仅拒收重叠 Z、允许不相交 Z
    assert!(
        validate_copy_texture_region(
            &m2d,
            &m2d,
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d::d2(1, 0),
            },
            Extent3d::d2(2, 2),
        )
        .is_err()
    );
    assert!(
        validate_copy_texture_region(
            &m2d,
            &m3d,
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            TextureCopyOrigin {
                texture: t2,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            Extent3d::d3(4, 4, 1),
        )
        .is_err()
    );
    assert!(
        validate_copy_texture_region(
            &m3d,
            &m3d,
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d { x: 0, y: 0, z: 0 },
            },
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d { x: 0, y: 0, z: 1 },
            },
            Extent3d::d3(4, 4, 2),
        )
        .is_err()
    );
    assert!(
        !validate_copy_texture_region(
            &m3d,
            &m3d,
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d { x: 0, y: 0, z: 0 },
            },
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d { x: 0, y: 0, z: 2 },
            },
            Extent3d::d3(4, 4, 2),
        )
        .expect("disjoint 3D Z slices allowed")
    );

    // copy_texture_to_buffer: 256 行对齐、offset % bpp、3D rows_per_image、先校验后允许零范围空拷贝
    let fp16 = meta_2d(4, 4, TextureFormat::Rgba16Float, TextureUsages::COPY_SRC);
    assert!(
        validate_copy_texture_to_buffer(
            &fp16,
            BufferUsages::COPY_DST,
            1024,
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            TextureDataLayout {
                offset: 4, // 8B/px 下非法
                bytes_per_row: 256,
                rows_per_image: Some(1),
            },
            Extent3d::d2(4, 1),
        )
        .is_err()
    );
    assert!(
        validate_copy_texture_to_buffer(
            &m2d,
            BufferUsages::COPY_DST,
            1024,
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 16, // 非 256 对齐
                rows_per_image: Some(4),
            },
            Extent3d::d2(0, 4),
        )
        .is_err()
    );
    assert!(
        validate_copy_texture_to_buffer(
            &m2d,
            BufferUsages::COPY_DST,
            1024,
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 256,
                rows_per_image: None,
            },
            Extent3d::d2(0, 4),
        )
        .expect("valid zero copy_texture_to_buffer")
        .is_none()
    );
    assert!(
        validate_copy_texture_to_buffer(
            &m3d,
            BufferUsages::COPY_DST,
            4096,
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 256,
                rows_per_image: None, // 3D 必填
            },
            Extent3d::d3(4, 4, 2),
        )
        .is_err()
    );
    assert!(
        validate_write_texture_region(
            &m3d,
            TextureCopyOrigin {
                texture: t1,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            4096,
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 16,
                rows_per_image: None,
            },
            Extent3d::d3(4, 4, 2),
        )
        .is_err()
    );
    assert_eq!(
        validate_readback_texture(&m2d, Extent3d::d2(4, 4), TextureFormat::Rgba8Unorm).unwrap(),
        (256, 1024)
    );
}

#[test]
fn bindings_pipelines_and_draw_state_validators_cover_all_vuid_boundaries() {
    let entries = [
        StaticBindSlotEntry {
            binding: 1,
            visibility: ShaderStageFlags::FRAGMENT,
            kind: BindingSlotKind::Sampler,
        },
        StaticBindSlotEntry {
            binding: 0,
            visibility: ShaderStageFlags::VERTEX_FRAGMENT,
            kind: BindingSlotKind::UniformBuffer {
                dynamic_offset: true,
                min_size: 64,
            },
        },
    ];
    let (sorted, fp1) = canonicalize_bind_slot_layout(&entries).expect("canonicalize");
    assert_eq!(sorted[0].binding, 0);
    let (_, fp2) = canonicalize_bind_slot_layout(&sorted).expect("same fp");
    assert_eq!(fp1, fp2);
    assert!(canonicalize_bind_slot_layout(&[entries[0], entries[0]]).is_err());

    let ubo_lim = BufferBindingLimits {
        offset_align: 256,
        min_size: 64,
        max_range: Some(65_536),
    };
    assert!(
        validate_buffer_binding(
            512,
            BufferUsages::UNIFORM,
            BufferUsages::UNIFORM,
            ubo_lim,
            4,
            Some(64)
        )
        .is_err()
    );
    assert_eq!(
        validate_buffer_binding(
            512,
            BufferUsages::UNIFORM,
            BufferUsages::UNIFORM,
            ubo_lim,
            0,
            Some(64)
        )
        .unwrap(),
        64
    );

    let specs = [DynamicUboSpec {
        binding: 0,
        base_offset: 0,
        window_size: 64,
        buffer_size: 512,
    }];
    assert!(validate_dynamic_offsets(&specs, &[4], 256).is_err());
    assert!(validate_dynamic_offsets(&specs, &[512], 256).is_err());
    validate_dynamic_offsets(&specs, &[256], 256).expect("valid dyn offset");

    let limits = RenderPipelineLimits {
        max_bind_groups: 8,
        max_root_constants_bytes: 128,
        max_color_targets: 8,
        max_vertex_buffers: 10,
        max_vertex_stride: 2048,
        max_vertex_location: 31,
        max_vertex_attr_offset: u64::from(u32::MAX),
        dual_source_blending: true,
    };
    let good_shader = ShaderModuleDescriptor {
        label: None,
        source: ShaderSourcePayload::Wgsl(""),
        vertex_entry: Some("vs"),
        fragment_entry: Some("fs"),
        compute_entry: None,
        sha256: None,
    };
    let layouts_9 = [BindSlotLayoutId::from_raw(1).unwrap(); 9];
    assert!(
        validate_render_pipeline_common(
            &RenderPipelineDescriptor {
                label: None,
                bind_slot_layouts: &layouts_9,
                root_constants_bytes: 0,
                shader: good_shader,
                vertex_buffers: &[],
                topology: PrimitiveTopology::TriangleList,
                color_targets: &[ColorTargetState {
                    format: TextureFormat::Bgra8Unorm,
                    blend: BlendMode::Replace,
                    write_mask: ColorWrites::ALL,
                }],
                depth_stencil: None,
            },
            &limits,
        )
        .is_err()
    );
    let overflow_attr = [VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: u64::from(u32::MAX) - 3,
        shader_location: 0,
    }];
    assert!(
        validate_render_pipeline_common(
            &RenderPipelineDescriptor {
                label: None,
                bind_slot_layouts: &[],
                root_constants_bytes: 0,
                shader: good_shader,
                vertex_buffers: &[VertexBufferLayout {
                    array_stride: 16,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &overflow_attr,
                }],
                topology: PrimitiveTopology::TriangleList,
                color_targets: &[],
                depth_stencil: Some(DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: CompareFunction::Less,
                }),
            },
            &limits,
        )
        .is_err()
    );
    assert!(
        validate_compute_pipeline_common(
            &ComputePipelineDescriptor {
                label: None,
                bind_slot_layouts: &layouts_9,
                root_constants_bytes: 0,
                shader: good_shader,
            },
            8,
            128,
        )
        .is_err()
    );

    assert!(
        validate_viewport(ViewportRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 10.0,
            min_depth: 0.0,
            max_depth: 1.0,
        })
        .is_err()
    );
    assert!(validate_scissor_rect(RectU32::new(8, 0, 8, 8), 12, 12).is_err());
    assert!(validate_vertex_buffer_binding(0, 10, 64, BufferUsages::VERTEX, 2, Some(8)).is_err());
    assert!(
        validate_index_buffer_binding(IndexFormat::Uint32, 16, BufferUsages::INDEX, 2, None)
            .is_err()
    );
    assert!(
        validate_index_buffer_binding(IndexFormat::Uint16, 16, BufferUsages::INDEX, 1, None)
            .is_err()
    );
    assert_eq!(
        validate_index_buffer_binding(IndexFormat::Uint16, 16, BufferUsages::INDEX, 2, Some(8))
            .unwrap(),
        8
    );
    assert!(validate_root_constants_write(4, 0, 0).is_err());
    assert!(validate_root_constants_write(4, 0, 16).unwrap());
    let inv = std::ops::Range { start: 5, end: 2 };
    assert!(validate_draw_ranges(&inv, &(0..1)).is_err());
    assert!(validate_draw_ranges(&(2..2), &(0..1)).unwrap());
    assert!(validate_draw_indexed_bounds(&inv, IndexFormat::Uint32, 64).is_err());
    assert!(validate_draw_indexed_bounds(&(0..5), IndexFormat::Uint16, 8).is_err());
    assert_eq!(
        validate_draw_indexed_bounds(&(1..4), IndexFormat::Uint16, 8).unwrap(),
        (2, 3)
    );

    // 3D RENDER_ATTACHMENT、未 4B 对齐顶点步幅/属性偏移及大 mip 移位护栏
    assert!(
        validate_texture_descriptor(
            &TextureDescriptor {
                label: None,
                size: Extent3d::d3(4, 4, 2),
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D3,
                format: TextureFormat::Rgba8Unorm,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            },
            16_384,
            2_048,
        )
        .is_err()
    );
    let unaligned_attr = [VertexAttribute {
        format: VertexFormat::Float32x2,
        offset: 2,
        shader_location: 0,
    }];
    assert!(
        validate_render_pipeline_common(
            &RenderPipelineDescriptor {
                label: None,
                bind_slot_layouts: &[],
                root_constants_bytes: 0,
                shader: good_shader,
                vertex_buffers: &[VertexBufferLayout {
                    array_stride: 6,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &[],
                }],
                topology: PrimitiveTopology::TriangleList,
                color_targets: &[],
                depth_stencil: Some(DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: CompareFunction::Less,
                }),
            },
            &limits,
        )
        .is_err()
    );
    assert!(
        validate_render_pipeline_common(
            &RenderPipelineDescriptor {
                label: None,
                bind_slot_layouts: &[],
                root_constants_bytes: 0,
                shader: good_shader,
                vertex_buffers: &[VertexBufferLayout {
                    array_stride: 16,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &unaligned_attr,
                }],
                topology: PrimitiveTopology::TriangleList,
                color_targets: &[],
                depth_stencil: Some(DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: CompareFunction::Less,
                }),
            },
            &limits,
        )
        .is_err()
    );
    let m3d = ValidatedTexMeta {
        size: Extent3d::d3(64, 64, 8),
        format: TextureFormat::Rgba8Unorm,
        dimension: TextureDimension::D3,
        usage: TextureUsages::COPY_SRC,
        mip_levels: 7,
    };
    assert_eq!(mip_extent(&m3d, 32), Extent3d::d3(1, 1, 1));
    assert_eq!(mip_extent(&m3d, 64), Extent3d::d3(1, 1, 1));

    // 整数颜色目标（Rg16Uint / R32Uint）禁止开启混合，且非零步幅顶点属性不得超出 array_stride
    for int_fmt in [TextureFormat::Rg16Uint, TextureFormat::R32Uint] {
        assert!(
            validate_render_pipeline_common(
                &RenderPipelineDescriptor {
                    label: None,
                    bind_slot_layouts: &[],
                    root_constants_bytes: 0,
                    shader: good_shader,
                    vertex_buffers: &[],
                    topology: PrimitiveTopology::TriangleList,
                    color_targets: &[ColorTargetState {
                        format: int_fmt,
                        blend: BlendMode::PremultipliedSrcOver,
                        write_mask: ColorWrites::ALL,
                    }],
                    depth_stencil: None,
                },
                &limits,
            )
            .is_err()
        );
        assert!(
            validate_render_pipeline_common(
                &RenderPipelineDescriptor {
                    label: None,
                    bind_slot_layouts: &[],
                    root_constants_bytes: 0,
                    shader: good_shader,
                    vertex_buffers: &[],
                    topology: PrimitiveTopology::TriangleList,
                    color_targets: &[ColorTargetState {
                        format: int_fmt,
                        blend: BlendMode::Replace,
                        write_mask: ColorWrites::ALL,
                    }],
                    depth_stencil: None,
                },
                &limits,
            )
            .is_ok()
        );
    }
    let out_of_stride_attr = [VertexAttribute {
        format: VertexFormat::Float32x4,
        offset: 8,
        shader_location: 0,
    }];
    assert!(
        validate_render_pipeline_common(
            &RenderPipelineDescriptor {
                label: None,
                bind_slot_layouts: &[],
                root_constants_bytes: 0,
                shader: good_shader,
                vertex_buffers: &[VertexBufferLayout {
                    array_stride: 16,
                    step_mode: VertexStepMode::Vertex,
                    attributes: &out_of_stride_attr,
                }],
                topology: PrimitiveTopology::TriangleList,
                color_targets: &[],
                depth_stencil: Some(DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: CompareFunction::Less,
                }),
            },
            &limits,
        )
        .is_err()
    );
}
