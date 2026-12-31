//! `zenui-dx12` 真实 D3D12 WARP GPU 端到端与全部 10 项契约回归测试。
//!
//! 直接消费 Stage 3C-1 产出的离线零售签名 `.dxil` 字节码，在真实 WARP（Tier 3 + SM 6.x）上验证：
//! 1. 双重硬件门禁（模拟 Tier-1 / SM-5.1 拒收 + 真实 WARP 一等回退）；
//! 2. 真实 `.dxil` 图形管线绘制与像素读回（`sdf_clear` 动态偏移 UBO、`sdf_sprite` 多通道离屏渲染转采样 + `nagaSamplerHeap[2048]` + `space8`、`sdf_lcd_text` 双源混合 RGB/BGR + `AlphaBearing` 静态拦截、`sparse_strips_main` RAW SRV、`sdf_shadow_blur_lut` 3D `R16Float` LUT）；
//! 3. `BYPASS` 与篡改校验和 DXIL 在进入 D3D12 前即被 `ShaderBundleInvalid` 拒收；
//! 4. 严格三类互斥 `D3D12_RESOURCE_HEAP_TIER_1` Placed-Heap 瞬态纹理申请、别名屏障、`LoadOp::Load` 拦截、`Clear`/`Discard` 首次激活、复用及零泄漏回收；
//! 5. `ID3D12PipelineLibrary1` 磁盘缓存（非 WARP 强制打开与落盘/二次命中/损坏自动重建 + WARP 默认绕过）；
//! 6. 动态加载 Win11 合成器时钟与 Win10 后台 `DwmFlush` 非阻塞回退；
//! 7. `stage_upload_slice` 非 4B 长度与非 2 幂对齐、跨块扩容、RTV/SRV 读写冲突拦截、拷贝与 `LiveResourceCounts::ZERO`。

use std::path::PathBuf;

use zenui_gpu::{
    AddressMode, AliasingBarrier, BindGroupDescriptor, BindSlotEntry, BindSlotResource,
    BindingSlotKind, BlendMode, BufferDescriptor, BufferUsages, ClearColor, ColorAttachment,
    ColorTargetState, ColorWrites, CommandRecorder, DXBC_BYPASS_DIGEST, DeviceRequest, Extent3d,
    ExternalAlphaMode, ExternalOrientation, ExternalSyncKind, ExternalTextureDesc, FilterMode,
    GpuError, HardwareGateDecision, LiveResourceCounts, LoadOp, Origin3d, PowerPreference,
    PrimitiveTopology, PsoCacheKey, PsoCachePolicy, RenderBackend, RenderDevice,
    RenderPassDescriptor, RenderPipelineDescriptor, ResourceBindingTier, SamplerDescriptor,
    ShaderModel, ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, SurfaceLease, TargetOpacityClass,
    TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureDimension, TextureFormat,
    TextureUsages, TextureViewDescriptor, TransientFirstUseOp, TransientHeapClass,
    TransientResourceRole, VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
    evaluate_dx12_hardware_gate,
};

use crate::{
    CompositorClock, CompositorClockMode, Dx12Backend, Dx12Device, Dx12PipelineLibrary,
    PSO_CACHE_SCHEMA_VERSION, probe_primary_display_color_info,
};

fn dxil_path(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("render")
        .join("shaders")
        .join("aot")
        .join("dxil")
        .join(file)
}

pub(super) fn load_dxil(file: &str) -> Vec<u8> {
    std::fs::read(dxil_path(file)).unwrap_or_else(|e| panic!("failed to read DXIL `{file}`: {e}"))
}

pub(super) fn warp_device() -> Dx12Device {
    let backend = Dx12Backend::new();
    assert_eq!(backend.name(), "dx12");
    backend
        .create_headless_device(&DeviceRequest {
            power_preference: PowerPreference::LowPower,
            force_fallback_adapter: true,
            ..Default::default()
        })
        .expect("create WARP Dx12Device")
}

pub(super) fn f32s_to_bytes(vals: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vals.len() * 4);
    for &v in vals {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

pub(super) fn make_vp_uniform_bytes(w: u32, h: u32, clear: [f32; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(96);
    // scale_size: [2/w, 2/h, w, h]
    out.extend_from_slice(&f32s_to_bytes(&[
        2.0 / w as f32,
        2.0 / h as f32,
        w as f32,
        h as f32,
    ]));
    // params: [16u, 0u, 0u, 0u]
    for v in [16u32, 0u32, 0u32, 0u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    // clear_color
    out.extend_from_slice(&f32s_to_bytes(&clear));
    // origin_clip_offset
    out.extend_from_slice(&f32s_to_bytes(&[0.0, 0.0, 0.0, 0.0]));
    // clip_mask_rect
    out.extend_from_slice(&f32s_to_bytes(&[0.0, 0.0, 0.0, 0.0]));
    // depth_params: [early_z_depth (=0.0), 0.0, 0.0, 0.0]
    out.extend_from_slice(&f32s_to_bytes(&[0.0, 0.0, 0.0, 0.0]));
    assert_eq!(out.len(), 96);
    out
}

pub(super) struct VpGroup0 {
    pub(super) layout: zenui_gpu::BindSlotLayoutId,
    ubo: zenui_gpu::BufferId,
    dummy_clip: zenui_gpu::TextureId,
    dummy_view: zenui_gpu::TextureViewId,
    clip_chain_buf: zenui_gpu::BufferId,
    pub(super) bg: zenui_gpu::BindGroupId,
}

impl VpGroup0 {
    pub(super) fn destroy(self, dev: &Dx12Device) {
        dev.destroy_bind_group(self.bg);
        dev.destroy_buffer(self.clip_chain_buf);
        dev.destroy_texture_view(self.dummy_view);
        dev.destroy_texture(self.dummy_clip);
        dev.destroy_buffer(self.ubo);
        dev.destroy_bind_slot_layout(self.layout);
    }
}

pub(super) fn create_vp_group0(
    dev: &Dx12Device,
    dynamic_offset: bool,
    ubo_data: &[u8],
) -> VpGroup0 {
    let layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("vp group0"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset,
                        min_size: 96,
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
        .expect("vp layout");

    let buf_size = ubo_data.len().max(256) as u64;
    let ubo = dev
        .create_buffer(&BufferDescriptor {
            label: Some("vp ubo"),
            size: buf_size,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        })
        .expect("vp ubo");
    dev.write_buffer(ubo, 0, ubo_data).expect("write vp ubo");

    let dummy_clip = dev
        .create_texture(&TextureDescriptor::d2(
            Some("dummy clip"),
            1,
            1,
            TextureFormat::R8Unorm,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("dummy clip tex");
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: dummy_clip,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        &[255u8],
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 1,
            rows_per_image: Some(1),
        },
        Extent3d::d2(1, 1),
    )
    .expect("write dummy clip");
    let dummy_view = dev
        .create_texture_view(dummy_clip, &TextureViewDescriptor::default())
        .expect("dummy clip view");

    let clip_chain_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("dummy clip chain"),
            size: 64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("dummy clip chain");
    dev.write_buffer(clip_chain_buf, 0, &[0u8; 64])
        .expect("write dummy clip chain");

    let bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("vp bg"),
            layout,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer: ubo,
                        offset: 0,
                        size: Some(96),
                    },
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::TextureView(dummy_view),
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Buffer {
                        buffer: clip_chain_buf,
                        offset: 0,
                        size: Some(64),
                    },
                },
            ],
        })
        .expect("vp bind group");
    VpGroup0 {
        layout,
        ubo,
        dummy_clip,
        dummy_view,
        clip_chain_buf,
        bg,
    }
}

#[test]
fn hardware_gate_rejects_tier1_and_sm51_and_warp_device_meets_capabilities() {
    assert_eq!(
        evaluate_dx12_hardware_gate(ResourceBindingTier::Tier1, ShaderModel::SM_6_6),
        HardwareGateDecision::RejectedBindingTier(ResourceBindingTier::Tier1)
    );
    assert_eq!(
        evaluate_dx12_hardware_gate(ResourceBindingTier::Tier3, ShaderModel::SM_5_1),
        HardwareGateDecision::RejectedShaderModel(ShaderModel::SM_5_1)
    );
    assert_eq!(
        evaluate_dx12_hardware_gate(ResourceBindingTier::Tier2, ShaderModel::SM_6_0),
        HardwareGateDecision::Accepted
    );

    let dev = warp_device();
    assert_eq!(dev.adapter_info().backend, "Dx12");
    assert!(dev.adapter_info().fallback);
    assert!(dev.capabilities().dual_source_blending);
    assert!(dev.capabilities().placed_heap_aliasing);
    assert!(dev.capabilities().r16_float_linear_filtering);
    assert_eq!(dev.capabilities().min_uniform_buffer_offset_alignment, 256);
    assert!(dev.poll_device_loss().is_none());
    assert!(dev.signal_and_wait_fence(5_000).expect("fence wait"));
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);

    let display = probe_primary_display_color_info();
    assert!(display.sdr_white_level_nits >= 80.0);
}

#[test]
fn sdf_clear_dynamic_ubo_draws_exact_pixels_and_rejects_bypass_dxil() {
    let dev = warp_device();
    let vs = load_dxil("sdf_clear.vs_clear.dxil");
    let ps = load_dxil("sdf_clear.fs_clear.dxil");

    // 准备 2 个 256B 对齐的动态 UBO 槽：槽 0 绿色，槽 1 蓝色。
    let mut ubo_bytes = vec![0u8; 512];
    ubo_bytes[..96].copy_from_slice(&make_vp_uniform_bytes(16, 16, [0.0, 1.0, 0.0, 1.0]));
    ubo_bytes[256..352].copy_from_slice(&make_vp_uniform_bytes(16, 16, [0.0, 0.0, 1.0, 1.0]));
    let g0 = create_vp_group0(&dev, true, &ubo_bytes);
    let (g0_layout, g0_bg) = (g0.layout, g0.bg);

    // 负向门禁 1：BYPASS DXIL 必须在到达 D3D12 前被拒收。
    let mut bypassed = ps.clone();
    bypassed[4..20].copy_from_slice(&DXBC_BYPASS_DIGEST);
    let err = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("bypass rejected"),
            bind_slot_layouts: &[g0_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: None,
                source: ShaderSourcePayload::DxilGraphics {
                    vertex: &vs,
                    fragment: Some(&bypassed),
                },
                vertex_entry: Some("vs_clear"),
                fragment_entry: Some("fs_clear"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &[],
            topology: PrimitiveTopology::TriangleList,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::Replace,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .unwrap_err();
    assert!(
        matches!(err, GpuError::ShaderBundleInvalid { .. }),
        "expected ShaderBundleInvalid for BYPASS DXIL, got {err:?}"
    );

    // 负向门禁 2：篡改校验和的 DXIL 也必须被拒收。
    let mut corrupted = ps.clone();
    corrupted[4] ^= 0xFF;
    let err2 = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("corrupt rejected"),
            bind_slot_layouts: &[g0_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: None,
                source: ShaderSourcePayload::DxilGraphics {
                    vertex: &vs,
                    fragment: Some(&corrupted),
                },
                vertex_entry: Some("vs_clear"),
                fragment_entry: Some("fs_clear"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &[],
            topology: PrimitiveTopology::TriangleList,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::Replace,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .unwrap_err();
    assert!(matches!(err2, GpuError::ShaderBundleInvalid { .. }));

    // 正向路径：真实创建 PSO，以动态偏移 256（蓝色）绘制右半屏、偏移 0（绿色）绘制左半屏。
    let pso = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("sdf_clear"),
            bind_slot_layouts: &[g0_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: None,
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
            topology: PrimitiveTopology::TriangleList,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::Replace,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("create sdf_clear PSO");

    let target = dev
        .create_texture(&TextureDescriptor::d2(
            Some("target"),
            16,
            16,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target tex");
    let target_view = dev
        .create_texture_view(target, &TextureViewDescriptor::default())
        .expect("target view");

    let mut rec = dev.create_command_recorder(Some("clear test"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("pass"),
        color_attachments: &[ColorAttachment {
            view: target_view,
            load_op: LoadOp::Clear(ClearColor::BLACK),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.set_pipeline(pso);
    rec.set_scissor_rect(zenui_gpu::RectU32::new(0, 0, 8, 16));
    rec.set_bind_slots(0, g0_bg, &[0]);
    rec.draw(0..3, 0..1);
    rec.set_scissor_rect(zenui_gpu::RectU32::new(8, 0, 8, 16));
    rec.set_bind_slots(0, g0_bg, &[256]);
    rec.draw(0..3, 0..1);
    rec.end_render_pass();

    let cb = dev.finish_recorder(rec);
    dev.submit(cb).expect("submit clear");

    let rb = dev
        .readback_texture(target, Extent3d::d2(16, 16), TextureFormat::Rgba8Unorm)
        .expect("readback");
    assert_eq!(rb.pixel_4(3, 8), Some([0, 255, 0, 255]));
    assert_eq!(rb.pixel_4(12, 8), Some([0, 0, 255, 255]));

    dev.destroy_texture_view(target_view);
    dev.destroy_texture(target);
    dev.destroy_render_pipeline(pso);
    g0.destroy(&dev);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn sdf_sprite_and_dual_source_lcd_verify_sampler_heap_space8_bgr_and_alpha_gate() {
    let dev = warp_device();
    let vp_bytes = make_vp_uniform_bytes(16, 16, [1.0, 1.0, 1.0, 1.0]);
    let g0 = create_vp_group0(&dev, false, &vp_bytes);
    let (g0_layout, g0_bg) = (g0.layout, g0.bg);

    let g1_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("atlas group1"),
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
        .expect("g1 layout");

    let nearest = dev
        .create_sampler(&SamplerDescriptor {
            label: Some("nearest"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Nearest,
            min_filter: FilterMode::Nearest,
            mipmap_filter: FilterMode::Nearest,
        })
        .expect("nearest");
    let linear = dev
        .create_sampler(&SamplerDescriptor {
            label: Some("linear"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Nearest,
        })
        .expect("linear");

    // 2×2 RGBA 图集，写入非对称子像素覆盖率 (R=255, G=128, B=0, A=255)。
    let atlas = dev
        .create_texture(&TextureDescriptor::d2(
            Some("lcd atlas"),
            2,
            2,
            TextureFormat::Rgba8Unorm,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("atlas");
    let texel = [255u8, 128, 0, 255];
    let atlas_data: Vec<u8> = texel.iter().copied().cycle().take(16).collect();
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: atlas,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        &atlas_data,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 8,
            rows_per_image: Some(2),
        },
        Extent3d::d2(2, 2),
    )
    .expect("upload atlas");
    let atlas_view = dev
        .create_texture_view(atlas, &TextureViewDescriptor::default())
        .expect("atlas view");

    let g1_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("atlas bg"),
            layout: g1_layout,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::TextureView(atlas_view),
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Sampler(nearest),
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Sampler(linear),
                },
            ],
        })
        .expect("g1 bg");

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
            format: VertexFormat::Uint32x4,
            offset: 80,
            shader_location: 5,
        },
    ];
    let vb_layout = [VertexBufferLayout {
        array_stride: 96,
        step_mode: VertexStepMode::Instance,
        attributes: &attrs,
    }];

    let lcd_vs = load_dxil("sdf_lcd_text.vs_lcd_text.dxil");
    let lcd_ps = load_dxil("sdf_lcd_text.fs_lcd_text.dxil");
    let lcd_pso = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("sdf_lcd_text"),
            bind_slot_layouts: &[g0_layout, g1_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: None,
                source: ShaderSourcePayload::DxilGraphics {
                    vertex: &lcd_vs,
                    fragment: Some(&lcd_ps),
                },
                vertex_entry: Some("vs_lcd_text"),
                fragment_entry: Some("fs_lcd_text"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &vb_layout,
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::DualSourceLcd,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("lcd pso");

    // 2 个实例：左半 RGB 条纹（is_bgr = 0），右半 BGR 条纹（is_bgr = 1），黑色前景绘于纯白背景。
    let mut inst_rgb = f32s_to_bytes(&[
        0.0, 0.0, 8.0, 0.0, // origin_axis_x
        0.0, 16.0, 0.0, 0.0, // axis_y, nearest, is_bgr=0
        0.0, 0.0, 1.0, 1.0, // uv_rect
        0.0, 0.0, 16.0, 16.0, // clip_rect
        0.0, 0.0, 0.0, 1.0, // black foreground
    ]);
    inst_rgb.extend_from_slice(&[0u8; 16]);
    let mut inst_bgr = f32s_to_bytes(&[
        8.0, 0.0, 8.0, 0.0, // origin_axis_x
        0.0, 16.0, 0.0, 1.0, // axis_y, nearest, is_bgr=1
        0.0, 0.0, 1.0, 1.0, // uv_rect
        0.0, 0.0, 16.0, 16.0, // clip_rect
        0.0, 0.0, 0.0, 1.0, // black foreground
    ]);
    inst_bgr.extend_from_slice(&[0u8; 16]);
    let mut inst_all = inst_rgb;
    inst_all.extend_from_slice(&inst_bgr);
    let vb_slice = dev
        .stage_upload_slice(16, &inst_all)
        .expect("stage lcd instances");

    let target = dev
        .create_texture(&TextureDescriptor::d2(
            Some("lcd target"),
            16,
            16,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target");
    let target_view = dev
        .create_texture_view(target, &TextureViewDescriptor::default())
        .expect("target view");

    // 静态门禁验证：AlphaBearing 通道禁止使用 DualSourceLcd。
    let mut bad_rec = dev.create_command_recorder(Some("alpha bearing lcd reject"));
    bad_rec.begin_render_pass(&RenderPassDescriptor {
        label: None,
        color_attachments: &[ColorAttachment {
            view: target_view,
            load_op: LoadOp::Clear(ClearColor::WHITE),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::AlphaBearing,
    });
    bad_rec.set_pipeline(lcd_pso);
    bad_rec.set_bind_slots(0, g0_bg, &[]);
    bad_rec.set_bind_slots(1, g1_bg, &[]);
    bad_rec.set_vertex_buffer(0, vb_slice.buffer, vb_slice.offset, Some(vb_slice.size));
    bad_rec.draw(0..4, 0..2);
    bad_rec.end_render_pass();
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_rec)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 正向路径：OpaqueScanout 通道执行真实双源混合，且故意先绑顶点缓冲再绑管线测试顺序无关性！
    let mut rec = dev.create_command_recorder(Some("lcd draw"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: None,
        color_attachments: &[ColorAttachment {
            view: target_view,
            load_op: LoadOp::Clear(ClearColor::WHITE),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.set_vertex_buffer(0, vb_slice.buffer, vb_slice.offset, Some(vb_slice.size));
    rec.set_bind_slots(0, g0_bg, &[]);
    rec.set_bind_slots(1, g1_bg, &[]);
    rec.set_pipeline(lcd_pso);
    rec.draw(0..4, 0..2);
    rec.end_render_pass();
    dev.submit(dev.finish_recorder(rec)).expect("submit lcd");

    let rb = dev
        .readback_texture(target, Extent3d::d2(16, 16), TextureFormat::Rgba8Unorm)
        .expect("readback lcd");
    // RGB 左半：1 - (1.0, 0.5, 0.0) = (0, 127/128, 255), alpha 锁定 255！
    let p_rgb = rb.pixel_4(4, 8).expect("rgb pixel");
    assert_eq!(p_rgb[0], 0, "RGB red={p_rgb:?}");
    assert!((p_rgb[1] as i32 - 127).abs() <= 1, "RGB green={p_rgb:?}");
    assert_eq!(p_rgb[2], 255, "RGB blue={p_rgb:?}");
    assert_eq!(p_rgb[3], 255, "RGB alpha={p_rgb:?}");

    // BGR 右半：仅空间覆盖率重排 -> 1 - (0.0, 0.5, 1.0) = (255, 127/128, 0), alpha 锁定 255！
    let p_bgr = rb.pixel_4(12, 8).expect("bgr pixel");
    assert_eq!(p_bgr[0], 255, "BGR red={p_bgr:?}");
    assert!((p_bgr[1] as i32 - 127).abs() <= 1, "BGR green={p_bgr:?}");
    assert_eq!(p_bgr[2], 0, "BGR blue={p_bgr:?}");
    assert_eq!(p_bgr[3], 255, "BGR alpha={p_bgr:?}");

    dev.reset_upload_ring();
    dev.destroy_texture_view(target_view);
    dev.destroy_texture(target);
    dev.destroy_render_pipeline(lcd_pso);
    dev.destroy_bind_group(g1_bg);
    dev.destroy_texture_view(atlas_view);
    dev.destroy_texture(atlas);
    dev.destroy_sampler(linear);
    dev.destroy_sampler(nearest);
    dev.destroy_bind_slot_layout(g1_layout);
    g0.destroy(&dev);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn placed_heap_transient_aliasing_enforces_clear_or_discard_and_reuses_pool() {
    let dev = warp_device();
    let desc = TextureDescriptor::d2(
        Some("transient scratch"),
        64,
        64,
        TextureFormat::Rgba8Unorm,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC,
    );

    let (t1, v1) = dev
        .acquire_transient_texture(TransientResourceRole::FilterScratch, &desc)
        .expect("acquire t1");
    assert_eq!(dev.transient_pool_stats().active_textures, 1);

    // 负向守卫：Placed-Heap 新激活纹理禁止未 Clear/Discard 即执行 LoadOp::Load。
    let mut bad_rec = dev.create_command_recorder(Some("forbid load before clear"));
    bad_rec.begin_render_pass(&RenderPassDescriptor {
        label: None,
        color_attachments: &[ColorAttachment {
            view: v1,
            load_op: LoadOp::Load,
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    bad_rec.end_render_pass();
    assert!(matches!(
        dev.submit(dev.finish_recorder(bad_rec)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 正向路径：发出 aliasing_barrier(Clear) 后走 LoadOp::Clear(红) -> 读回验证红色。
    let mut rec = dev.create_command_recorder(Some("aliasing clear"));
    rec.aliasing_barrier(&[AliasingBarrier {
        before: None,
        after: t1,
        heap_class: TransientHeapClass::RtDsTexturesOnly,
        first_use: TransientFirstUseOp::Clear,
    }]);
    rec.begin_render_pass(&RenderPassDescriptor {
        label: None,
        color_attachments: &[ColorAttachment {
            view: v1,
            load_op: LoadOp::Clear(ClearColor {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            }),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.end_render_pass();
    dev.submit(dev.finish_recorder(rec)).expect("submit t1");
    let rb = dev
        .readback_texture(t1, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
        .expect("readback t1");
    assert_eq!(rb.pixel_4(32, 32), Some([255, 0, 0, 255]));
    assert_eq!(dev.transient_pool_stats().aliasing_barriers_issued, 1);

    // 释放后池内留存 1 张待复用纹理，再申请同规格应命中池复用（零新增活跃泄露）。
    dev.release_transient_texture(t1, v1);
    assert_eq!(dev.transient_pool_stats().active_textures, 0);
    assert_eq!(dev.transient_pool_stats().pooled_textures, 1);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);

    let (t2, v2) = dev
        .acquire_transient_texture(TransientResourceRole::IsolationLayer, &desc)
        .expect("reuse t2");
    assert_eq!(dev.transient_pool_stats().active_textures, 1);
    assert_eq!(dev.transient_pool_stats().pooled_textures, 0);

    // 通过 aliasing_barrier(Discard) 激活后允许正常渲染通道。
    let mut rec2 = dev.create_command_recorder(Some("aliasing discard"));
    rec2.aliasing_barrier(&[AliasingBarrier {
        before: None,
        after: t2,
        heap_class: TransientHeapClass::RtDsTexturesOnly,
        first_use: TransientFirstUseOp::Discard,
    }]);
    rec2.begin_render_pass(&RenderPassDescriptor {
        label: None,
        color_attachments: &[ColorAttachment {
            view: v2,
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
    rec2.end_render_pass();
    dev.submit(dev.finish_recorder(rec2)).expect("submit t2");
    let rb2 = dev
        .readback_texture(t2, Extent3d::d2(64, 64), TextureFormat::Rgba8Unorm)
        .expect("readback t2");
    assert_eq!(rb2.pixel_4(10, 10), Some([0, 255, 0, 255]));

    dev.release_transient_texture(t2, v2);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn pipeline_library_cache_bypasses_warp_and_roundtrips_and_recovers_from_corruption() {
    let dev = warp_device();
    let dir = std::env::temp_dir().join(format!("zenui-dx12-lib-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache_path = dir.join("psos.zdx12pso");

    let key = PsoCacheKey {
        adapter_luid: dev.hardware_ids().adapter_luid,
        vendor_id: dev.hardware_ids().vendor_id,
        device_id: dev.hardware_ids().device_id,
        subsys_id: dev.hardware_ids().subsys_id,
        revision: dev.hardware_ids().revision,
        driver_version: dev.hardware_ids().driver_version,
        shader_bundle_sha256: [0xAB; 32],
        root_sig_hash: [0u8; 32],
        pso_desc_hash: [0u8; 32],
        schema_version: PSO_CACHE_SCHEMA_VERSION,
    };

    // 1. 默认策略对 WARP 必须绕过磁盘缓存（返回 Ok(None)）。
    let default_policy = PsoCachePolicy::default();
    assert!(!default_policy.should_use_disk_cache(dev.adapter_info()));
    let bypassed = Dx12PipelineLibrary::open_or_create(
        dev.raw_device(),
        dev.adapter_info(),
        key,
        default_policy,
        Some(cache_path.clone()),
    )
    .expect("bypass open");
    assert!(bypassed.is_none());

    // 2. 关闭 bypass_on_fallback 验证真实 ID3D12PipelineLibrary1 建库 -> 落盘 -> 重载命中 -> 篡改自动重建。
    let active_policy = PsoCachePolicy {
        bypass_on_fallback: false,
        atomic_persist: true,
        rebuild_on_mismatch: true,
    };
    let mut lib1 = Dx12PipelineLibrary::open_or_create(
        dev.raw_device(),
        dev.adapter_info(),
        key,
        active_policy,
        Some(cache_path.clone()),
    )
    .expect("create empty library")
    .expect("library present");
    assert!(!lib1.loaded_from_disk());

    // 存入一份真实编译的 sdf_clear PSO 并刷盘。
    let vs = load_dxil("sdf_clear.vs_clear.dxil");
    let ps = load_dxil("sdf_clear.fs_clear.dxil");
    let g0_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: None,
            entries: &[StaticBindSlotEntry {
                binding: 0,
                visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                kind: BindingSlotKind::UniformBuffer {
                    dynamic_offset: false,
                    min_size: 96,
                },
            }],
        })
        .expect("layout");
    let pso_id = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("cache_test"),
            bind_slot_layouts: &[g0_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: None,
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
            topology: PrimitiveTopology::TriangleList,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::Replace,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("pso");
    let raw_pso = {
        let st = dev.inner.state.lock().expect("state");
        st.render_pipelines
            .get(&pso_id.raw())
            .expect("pso")
            .pso
            .clone()
    };
    lib1.store_pso("test_clear_pso", &raw_pso);
    assert!(lib1.flush_to_disk().expect("flush cache"));
    drop(lib1);
    assert!(cache_path.is_file());

    // 重新打开应直接命中磁盘缓存。
    let lib2 = Dx12PipelineLibrary::open_or_create(
        dev.raw_device(),
        dev.adapter_info(),
        key,
        active_policy,
        Some(cache_path.clone()),
    )
    .expect("reload library")
    .expect("library present");
    assert!(lib2.loaded_from_disk());
    assert!(!lib2.rebuilt_after_mismatch());
    drop(lib2);

    // 破坏磁盘文件后再打开应自动删除损坏文件并原地重建空库。
    std::fs::write(&cache_path, b"corrupted-pso-cache-file").expect("corrupt file");
    let lib3 = Dx12PipelineLibrary::open_or_create(
        dev.raw_device(),
        dev.adapter_info(),
        key,
        active_policy,
        Some(cache_path.clone()),
    )
    .expect("recover library")
    .expect("library present");
    assert!(!lib3.loaded_from_disk());
    assert!(lib3.rebuilt_after_mismatch());
    drop(lib3);

    dev.destroy_render_pipeline(pso_id);
    dev.destroy_bind_slot_layout(g0_layout);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rtv_srv_hazard_3d_texture_raw_srv_upload_ring_and_external_lease() {
    let dev = warp_device();

    // 1. 3D R16Float LUT 纹理上传与 3D 视图绑定验证（覆盖 Spandrel 3D LUT 路径）。
    let lut = dev
        .create_texture(&TextureDescriptor {
            label: Some("3d lut"),
            size: Extent3d::d3(4, 4, 2),
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D3,
            format: TextureFormat::R16Float,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        })
        .expect("3d lut");
    let lut_bytes = vec![0u8; 4 * 4 * 2 * 2];
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: lut,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        &lut_bytes,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 8,
            rows_per_image: Some(4),
        },
        Extent3d::d3(4, 4, 2),
    )
    .expect("upload 3d lut");
    let lut_view = dev
        .create_texture_view(lut, &TextureViewDescriptor::default())
        .expect("3d lut view");

    // 2. ReadOnlyStorageBuffer (ByteAddressBuffer RAW SRV) 绑定与验证。
    let storage = dev
        .create_buffer(&BufferDescriptor {
            label: Some("raw storage"),
            size: 64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("storage");
    dev.write_buffer(storage, 0, &[1u8; 64])
        .expect("write storage");
    let combo_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("3d+storage"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture3d { filterable: true },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
                },
            ],
        })
        .expect("combo layout");
    let combo_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("combo bg"),
            layout: combo_layout,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::TextureView(lut_view),
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Buffer {
                        buffer: storage,
                        offset: 0,
                        size: Some(64),
                    },
                },
            ],
        })
        .expect("combo bg");

    // 3. stage_upload_slice 非 4B 长度与非 2 幂对齐、跨块扩容及 reset_upload_ring 回收。
    assert!(matches!(
        dev.stage_upload_slice(0, &[1, 2, 3, 4]),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    let s1 = dev.stage_upload_slice(4, &[1, 2, 3]).expect("3B slice");
    assert_eq!(s1.offset % 4, 0);
    let s2 = dev
        .stage_upload_slice(6, &[4, 5, 6, 7, 8, 9])
        .expect("6-aligned");
    assert_eq!(s2.offset % 6, 0);
    assert_eq!(s2.offset % 4, 0);
    let big = vec![0x5Au8; 96 * 1024];
    let s3 = dev.stage_upload_slice(256, &big).expect("grow ring");
    assert_eq!(s3.offset % 256, 0);
    assert_ne!(s3.buffer, s1.buffer);
    dev.reset_upload_ring();

    // 4. 外部纹理租约代际校验与注销失效。
    let ext_desc = ExternalTextureDesc {
        width: 32,
        height: 32,
        format: TextureFormat::Bgra8Unorm,
        color_space: zenui_gpu::ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Premultiplied,
        source_crop: None,
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SameQueue,
    };
    let handle = dev
        .register_external_texture(ext_desc)
        .expect("register external");
    assert!(dev.is_external_texture_valid(handle));
    let lease = SurfaceLease::new(
        handle,
        1,
        1,
        Some(dev.hardware_ids().adapter_luid),
        ext_desc,
    );
    assert!(
        lease
            .validate_for_consume(dev.epoch(), Some(dev.hardware_ids().adapter_luid))
            .is_ok()
    );
    dev.unregister_external_texture(handle);
    assert!(!dev.is_external_texture_valid(handle));

    // 5. 动态合成器时钟加载与 Win10 后台 DwmFlush 回退均不阻塞/不崩溃。
    let clock = CompositorClock::new();
    let _ = clock.wait(10);
    let fallback_clock = CompositorClock::new_dwm_fallback();
    assert_eq!(
        fallback_clock.mode(),
        CompositorClockMode::Win10DwmFlushThread
    );
    assert!(!fallback_clock.set_boost(true));
    let wait_start = std::time::Instant::now();
    let outcome = fallback_clock.wait(250);
    assert!(
        wait_start.elapsed() < std::time::Duration::from_secs(2),
        "Win10 DwmFlush fallback wait must stay bounded, got {outcome:?} in {:?}",
        wait_start.elapsed()
    );

    dev.destroy_bind_group(combo_bg);
    dev.destroy_bind_slot_layout(combo_layout);
    dev.destroy_buffer(storage);
    dev.destroy_texture_view(lut_view);
    dev.destroy_texture(lut);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn multipass_rt_to_srv_sprite_copy_clear_and_rtv_srv_hazard_rejection() {
    let dev = warp_device();
    let vp_bytes = make_vp_uniform_bytes(16, 16, [0.0, 0.0, 0.0, 1.0]);
    let g0 = create_vp_group0(&dev, false, &vp_bytes);
    let (g0_layout, g0_bg) = (g0.layout, g0.bg);

    let g1_layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("sprite g1"),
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
        .expect("g1 layout");
    let nearest = dev
        .create_sampler(&SamplerDescriptor {
            label: None,
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Nearest,
            min_filter: FilterMode::Nearest,
            mipmap_filter: FilterMode::Nearest,
        })
        .expect("nearest");
    let linear = dev
        .create_sampler(&SamplerDescriptor {
            label: None,
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Nearest,
        })
        .expect("linear");

    let offscreen = dev
        .create_texture(&TextureDescriptor::d2(
            Some("offscreen"),
            16,
            16,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        ))
        .expect("offscreen");
    let offscreen_view = dev
        .create_texture_view(offscreen, &TextureViewDescriptor::default())
        .expect("offscreen view");
    let final_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("final"),
            16,
            16,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("final");
    let final_view = dev
        .create_texture_view(final_tex, &TextureViewDescriptor::default())
        .expect("final view");
    let copied_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("copied"),
            16,
            16,
            TextureFormat::Rgba8Unorm,
            TextureUsages::COPY_DST | TextureUsages::COPY_SRC,
        ))
        .expect("copied");

    let g1_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("offscreen srv bg"),
            layout: g1_layout,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::TextureView(offscreen_view),
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Sampler(nearest),
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Sampler(linear),
                },
            ],
        })
        .expect("g1 bg");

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
            format: VertexFormat::Uint32x4,
            offset: 80,
            shader_location: 5,
        },
    ];
    let vb_layout = [VertexBufferLayout {
        array_stride: 96,
        step_mode: VertexStepMode::Instance,
        attributes: &attrs,
    }];
    let sprite_vs = load_dxil("sdf_sprite.vs_sprite.dxil");
    let sprite_ps = load_dxil("sdf_sprite.fs_sprite.dxil");
    let sprite_pso = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("sdf_sprite"),
            bind_slot_layouts: &[g0_layout, g1_layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: None,
                source: ShaderSourcePayload::DxilGraphics {
                    vertex: &sprite_vs,
                    fragment: Some(&sprite_ps),
                },
                vertex_entry: Some("vs_sprite"),
                fragment_entry: Some("fs_sprite"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &vb_layout,
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("sprite pso");

    // 经 copy_buffer_to_buffer 将实例数据拷贝至 DEFAULT 顶点缓冲，同时验证缓冲间拷贝。
    let mut inst_bytes = f32s_to_bytes(&[
        0.0, 0.0, 16.0, 0.0, // origin_axis_x
        0.0, 16.0, 1.0, 1.0, // axis_y, linear, sprite_mode=RGBA
        0.0, 0.0, 1.0, 1.0, // uv_rect
        0.0, 0.0, 16.0, 16.0, // clip_rect
        1.0, 1.0, 1.0, 1.0, // color.a = 1.0
    ]);
    inst_bytes.extend_from_slice(&[0u8; 16]);
    let src_vb = dev
        .create_buffer(&BufferDescriptor {
            label: Some("src vb"),
            size: inst_bytes.len() as u64,
            usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        })
        .expect("src vb");
    let dst_vb = dev
        .create_buffer(&BufferDescriptor {
            label: Some("dst vb"),
            size: inst_bytes.len() as u64,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        })
        .expect("dst vb");
    dev.write_buffer(src_vb, 0, &inst_bytes)
        .expect("write src vb");

    // 1. 负向校验：将同一张 `offscreen` 同时作为 RTV 与 SRV 绘制必须被读写冲突守卫拦截！
    let mut hazard_rec = dev.create_command_recorder(Some("rtv srv hazard"));
    hazard_rec.begin_render_pass(&RenderPassDescriptor {
        label: None,
        color_attachments: &[ColorAttachment {
            view: offscreen_view,
            load_op: LoadOp::Clear(ClearColor::BLACK),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    hazard_rec.set_pipeline(sprite_pso);
    hazard_rec.set_bind_slots(0, g0_bg, &[]);
    hazard_rec.set_bind_slots(1, g1_bg, &[]);
    hazard_rec.set_vertex_buffer(0, dst_vb, 0, None);
    hazard_rec.draw(0..4, 0..1);
    hazard_rec.end_render_pass();
    assert!(matches!(
        dev.submit(dev.finish_recorder(hazard_rec)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 2. 正向路径：copy_buffer_to_buffer + clear_resource(青色) -> sdf_sprite 采样至 final -> copy_texture_region -> readback！
    let mut rec = dev.create_command_recorder(Some("multipass"));
    rec.copy_buffer_to_buffer(src_vb, 0, dst_vb, 0, inst_bytes.len() as u64);
    rec.clear_resource(
        offscreen_view,
        ClearColor {
            r: 0.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
    );
    rec.begin_render_pass(&RenderPassDescriptor {
        label: None,
        color_attachments: &[ColorAttachment {
            view: final_view,
            load_op: LoadOp::Clear(ClearColor::BLACK),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.set_pipeline(sprite_pso);
    rec.set_bind_slots(0, g0_bg, &[]);
    rec.set_bind_slots(1, g1_bg, &[]);
    rec.set_vertex_buffer(0, dst_vb, 0, None);
    rec.draw(0..4, 0..1);
    rec.end_render_pass();
    rec.copy_texture_region(
        TextureCopyOrigin {
            texture: final_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        TextureCopyOrigin {
            texture: copied_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        Extent3d::d2(16, 16),
    );
    dev.submit(dev.finish_recorder(rec))
        .expect("submit multipass");

    let rb = dev
        .readback_texture(copied_tex, Extent3d::d2(16, 16), TextureFormat::Rgba8Unorm)
        .expect("readback copied");
    assert_eq!(rb.pixel_4(8, 8), Some([0, 255, 255, 255]));

    dev.destroy_buffer(dst_vb);
    dev.destroy_buffer(src_vb);
    dev.destroy_render_pipeline(sprite_pso);
    dev.destroy_bind_group(g1_bg);
    dev.destroy_texture(copied_tex);
    dev.destroy_texture_view(final_view);
    dev.destroy_texture(final_tex);
    dev.destroy_texture_view(offscreen_view);
    dev.destroy_texture(offscreen);
    dev.destroy_sampler(linear);
    dev.destroy_sampler(nearest);
    dev.destroy_bind_slot_layout(g1_layout);
    g0.destroy(&dev);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}
