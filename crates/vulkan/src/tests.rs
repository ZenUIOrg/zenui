//! `zenui-vulkan` 跨平台 SPIR-V、`VkPipelineCache`、Dynamic Rendering、Wayland 协商、DMA-BUF 与 Linux 原生测试。

use zenui_gpu::{
    AotBindingManifest, ClearColor, ColorSpace, ExternalAlphaMode, ExternalOrientation,
    ExternalSyncKind, HlslAotBindingMap, LoadOp, PsoCacheKey, PsoCachePolicy, ResourceState,
    SpirvAotBindingMap, SpirvBindingTarget, StoreOp, TextureFormat, TransientFirstUseOp,
};

use crate::{
    DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR,
    DmaBufPlane, DmaBufSurfaceDesc, LinuxDisplayServer, SPIRV_MAGIC, VulkanCacheDecodeError,
    VulkanImageLayout, WaylandProtocolCaps, decode_spirv_words, decode_vk_cache_file,
    drm_fourcc_to_texture_format, encode_vk_cache_file, negotiate_linux_presentation,
    persist_vk_cache_atomic, plan_aliasing_first_use, plan_dynamic_attachment, plan_state_barrier,
    should_use_disk_pipeline_cache, validate_spirv_binding_manifest, validate_spirv_bytes,
};

#[test]
fn spirv_validator_and_binding_manifest_check_magic_alignment_and_duplicates() {
    let words: [u32; 6] = [SPIRV_MAGIC, 0x0001_0300, 0, 16, 0, 0x0002_0011];
    let mut bytes = Vec::with_capacity(24);
    for w in words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    let (hdr, decoded) = decode_spirv_words(&bytes).expect("valid SPIR-V 1.3");
    assert_eq!(
        (hdr.major, hdr.minor, hdr.id_bound, hdr.word_count),
        (1, 3, 16, 6)
    );
    assert_eq!(decoded, words);
    assert_eq!(validate_spirv_bytes(&bytes).expect("validate"), hdr);

    // 非 4 字节对齐或坏魔数拒收
    assert!(validate_spirv_bytes(&bytes[..22]).is_err());
    let mut bad_magic = bytes.clone();
    bad_magic[0] ^= 0xFF;
    assert!(validate_spirv_bytes(&bad_magic).is_err());

    let mut manifest = AotBindingManifest {
        hlsl: HlslAotBindingMap::default(),
        msl_entries: Vec::new(),
        spirv: SpirvAotBindingMap {
            bindings: vec![
                SpirvBindingTarget {
                    group: 0,
                    binding: 0,
                },
                SpirvBindingTarget {
                    group: 0,
                    binding: 1,
                },
            ],
        },
    };
    validate_spirv_binding_manifest(&manifest).expect("valid SPIR-V manifest");
    manifest.spirv.bindings.push(SpirvBindingTarget {
        group: 0,
        binding: 1,
    });
    assert!(validate_spirv_binding_manifest(&manifest).is_err());
}

#[test]
fn vk_pipeline_cache_header_binds_uuid_key_and_sha256_and_bypasses_lavapipe() {
    let uuid = [0x42u8; 16];
    let key = PsoCacheKey {
        adapter_luid: 0xDEAD_BEEF,
        vendor_id: 0x10DE,
        device_id: 0x2684,
        subsys_id: 0,
        revision: 1,
        driver_version: 55000,
        shader_bundle_sha256: [0xCD; 32],
        root_sig_hash: [0x33; 32],
        pso_desc_hash: [0x44; 32],
        schema_version: 1,
    };
    let policy = PsoCachePolicy::default();
    assert!(should_use_disk_pipeline_cache(policy, false));
    assert!(!should_use_disk_pipeline_cache(policy, true));

    let payload = b"vk-pipeline-cache-blob-v1";
    let encoded = encode_vk_cache_file(uuid, &key, payload);
    let (hdr, decoded) = decode_vk_cache_file(&encoded, uuid, &key).expect("decode cache");
    assert_eq!(hdr.pipeline_cache_uuid, uuid);
    assert_eq!(decoded, payload);

    let mut bad_uuid = uuid;
    bad_uuid[0] ^= 1;
    assert_eq!(
        decode_vk_cache_file(&encoded, bad_uuid, &key),
        Err(VulkanCacheDecodeError::UuidMismatch)
    );

    let mut bad_key = key;
    bad_key.driver_version += 1;
    assert_eq!(
        decode_vk_cache_file(&encoded, uuid, &bad_key),
        Err(VulkanCacheDecodeError::KeyMismatch)
    );

    let mut corrupt = encoded.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    assert_eq!(
        decode_vk_cache_file(&corrupt, uuid, &key),
        Err(VulkanCacheDecodeError::ChecksumMismatch)
    );

    let dir = std::env::temp_dir().join(format!("zenui-vk-cache-{}", std::process::id()));
    let path = dir.join("pipeline.zvpc");
    persist_vk_cache_atomic(&path, uuid, &key, payload).expect("atomic persist");
    let raw = std::fs::read(&path).expect("read persisted cache");
    let (_, disk_payload) = decode_vk_cache_file(&raw, uuid, &key).expect("decode persisted");
    assert_eq!(disk_payload, payload);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dynamic_rendering_and_synchronization2_enforce_aliasing_first_use() {
    assert!(
        plan_dynamic_attachment(LoadOp::<ClearColor>::Load, StoreOp::Store, false, true).is_err()
    );
    let cleared = plan_dynamic_attachment(
        LoadOp::Clear(ClearColor::BLACK),
        StoreOp::Store,
        false,
        true,
    )
    .expect("clear allowed after aliasing");
    assert!(cleared.clear);
    assert_eq!(cleared.layout, VulkanImageLayout::ColorAttachmentOptimal);

    let bar = plan_state_barrier(ResourceState::RenderTarget, ResourceState::ShaderResource);
    assert_eq!(bar.old_layout, VulkanImageLayout::ColorAttachmentOptimal);
    assert_eq!(bar.new_layout, VulkanImageLayout::ShaderReadOnlyOptimal);

    // 验证 IndexBuffer 与 VertexOrConstantBuffer 阶段/访问掩码满足 synchronization2 VUID（不将 UNIFORM_READ 放于纯 VERTEX_INPUT）
    let idx_bar = plan_state_barrier(ResourceState::UnorderedAccess, ResourceState::IndexBuffer);
    assert_eq!(idx_bar.dst_stage, crate::VulkanStageMask::VERTEX_INPUT);
    assert_eq!(idx_bar.dst_access, crate::VulkanAccessMask::INDEX_READ);
    let ubo_bar = plan_state_barrier(
        ResourceState::UnorderedAccess,
        ResourceState::VertexOrConstantBuffer,
    );
    assert_eq!(
        ubo_bar.dst_stage,
        crate::VulkanStageMask::VERTEX_INPUT_AND_SHADERS
    );
    assert_eq!(
        ubo_bar.dst_access,
        crate::VulkanAccessMask::VERTEX_AND_UNIFORM_READ
    );

    let alias = plan_aliasing_first_use(TransientFirstUseOp::Discard, ResourceState::RenderTarget)
        .expect("aliasing transition");
    assert_eq!(alias.old_layout, VulkanImageLayout::Undefined);
    assert_eq!(alias.new_layout, VulkanImageLayout::ColorAttachmentOptimal);

    // Vulkan 规范禁止 `newLayout == VK_IMAGE_LAYOUT_UNDEFINED`：目标态 Common 必须规范化为 General
    let to_common = plan_state_barrier(ResourceState::RenderTarget, ResourceState::Common);
    assert_eq!(
        to_common.old_layout,
        VulkanImageLayout::ColorAttachmentOptimal
    );
    assert_eq!(to_common.new_layout, VulkanImageLayout::General);
    let alias_common = plan_aliasing_first_use(TransientFirstUseOp::Discard, ResourceState::Common)
        .expect("aliasing common transition");
    assert_eq!(alias_common.old_layout, VulkanImageLayout::Undefined);
    assert_eq!(alias_common.new_layout, VulkanImageLayout::General);
}

#[test]
fn wayland_negotiation_and_dmabuf_validation_degrade_safely() {
    let full_wayland = WaylandProtocolCaps {
        xdg_shell: true,
        drm_syncobj_v1: true,
        color_management_v1: true,
        linux_dmabuf_v1: true,
        vk_explicit_sync_ready: true,
        x11_fallback_available: true,
    };
    let plan = negotiate_linux_presentation(
        LinuxDisplayServer::Wayland,
        full_wayland,
        ColorSpace::LinearScRgb,
    );
    assert_eq!(plan.display_server, LinuxDisplayServer::Wayland);
    assert!(plan.explicit_sync_enabled);
    assert!(plan.dmabuf_import_enabled);
    assert_eq!(plan.effective_color_space, ColorSpace::LinearScRgb);
    assert_eq!(plan.effective_format, TextureFormat::Rgba16Float);

    // 缺失 syncobj 与 color_management 时自动安全降级，绝不伪报
    let minimal_wayland = WaylandProtocolCaps {
        xdg_shell: true,
        ..Default::default()
    };
    let deg = negotiate_linux_presentation(
        LinuxDisplayServer::Wayland,
        minimal_wayland,
        ColorSpace::LinearScRgb,
    );
    assert_eq!(deg.display_server, LinuxDisplayServer::Wayland);
    assert!(!deg.explicit_sync_enabled);
    assert_eq!(deg.effective_color_space, ColorSpace::LegacySrgb8);
    assert_eq!(deg.effective_format, TextureFormat::Bgra8Unorm);

    // 缺失 xdg_shell 时回退至 X11 或无头
    let x11_fallback = negotiate_linux_presentation(
        LinuxDisplayServer::Wayland,
        WaylandProtocolCaps {
            x11_fallback_available: true,
            ..Default::default()
        },
        ColorSpace::LegacySrgb8,
    );
    assert_eq!(x11_fallback.display_server, LinuxDisplayServer::X11);

    assert_eq!(
        drm_fourcc_to_texture_format(DRM_FORMAT_ARGB8888),
        Some(TextureFormat::Bgra8Unorm)
    );
    assert_eq!(
        drm_fourcc_to_texture_format(DRM_FORMAT_ABGR16161616F),
        Some(TextureFormat::Rgba16Float)
    );

    let mut dmabuf = DmaBufSurfaceDesc {
        width: 128,
        height: 64,
        drm_fourcc: DRM_FORMAT_ARGB8888,
        drm_modifier: DRM_FORMAT_MOD_LINEAR,
        planes: vec![DmaBufPlane {
            offset: 0,
            stride: 512,
            fd_index: 0,
        }],
        color_space: ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Premultiplied,
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SharedFence { value: 7 },
    };
    let ext = dmabuf.to_external_texture_desc().expect("valid dmabuf");
    assert_eq!(ext.format, TextureFormat::Bgra8Unorm);
    assert_eq!(ext.sync, ExternalSyncKind::SharedFence { value: 7 });

    dmabuf.drm_modifier = DRM_FORMAT_MOD_INVALID;
    assert!(dmabuf.to_external_texture_desc().is_err());
    dmabuf.drm_modifier = DRM_FORMAT_MOD_LINEAR;
    dmabuf.planes[0].stride = 100;
    assert!(dmabuf.to_external_texture_desc().is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn linux_vulkan13_headless_timeline_and_zero_leak_smoke() {
    use zenui_gpu::{
        AliasingBarrier, BarrierResource, BufferDescriptor, BufferUsages, ClearColor,
        ColorAttachment, CommandRecorder, DeviceRequest, Extent3d, LiveResourceCounts, Origin3d,
        RenderBackend, RenderDevice, RenderPassDescriptor, ResourceBarrier, TargetOpacityClass,
        TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureDimension, TextureUsages,
        TextureViewDescriptor, TransientHeapClass,
    };

    let backend = crate::VulkanBackend::new();
    let Ok(dev) = backend.create_headless_device(&DeviceRequest::default()) else {
        // CI runner without Vulkan 1.3 ICD / Lavapipe skips gracefully.
        return;
    };
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
    assert_eq!(dev.adapter_info().backend, "Vulkan");
    assert!(dev.capabilities().compute_shaders);
    assert!(
        !dev.wait_fence(999_999, 0)
            .expect("unsignaled timeline fence")
    );

    // 缓冲读写 + 离屏纹理清屏与读回 + 零泄漏校验
    let buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("vk smoke buf"),
            size: 16,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        })
        .expect("buf");
    let src = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    dev.write_buffer(buf, 0, &src).expect("write");
    let back = dev.readback_buffer(buf, 0, 16).expect("readback");
    assert_eq!(back, src);

    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("vk clear tex"),
            4,
            4,
            TextureFormat::Rgba8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
        ))
        .expect("tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("view");
    let mut rec = dev.create_command_recorder(Some("vk clear"));
    rec.clear_resource(view, ClearColor::from_premul_rgba8([64, 128, 192, 255]));
    let cmd_clear = dev.finish_recorder(rec);

    // 交错录制 `LoadOp::Load` 与中途 `readback_texture`：提交期前置修补须无 VUID 错且完整保留像素
    let mut rec_load = dev.create_command_recorder(Some("vk interleaved load"));
    rec_load.begin_render_pass(&RenderPassDescriptor {
        label: Some("vk load pass"),
        color_attachments: &[ColorAttachment {
            view,
            load_op: LoadOp::Load,
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::AlphaBearing,
    });
    rec_load.end_render_pass();
    let cmd_load = dev.finish_recorder(rec_load);

    dev.submit(cmd_clear).expect("submit clear");
    let pixels = dev
        .readback_texture(
            tex,
            zenui_gpu::Extent3d::d2(4, 4),
            TextureFormat::Rgba8Unorm,
        )
        .expect("readback_texture");
    assert_eq!(pixels.pixel_4(0, 0), Some([64, 128, 192, 255]));

    dev.submit(cmd_load).expect("submit interleaved load");
    let pixels_after = dev
        .readback_texture(
            tex,
            zenui_gpu::Extent3d::d2(4, 4),
            TextureFormat::Rgba8Unorm,
        )
        .expect("readback_texture after load");
    assert_eq!(pixels_after.pixel_4(0, 0), Some([64, 128, 192, 255]));

    // 多 mip 纹理 `LoadOp::Clear` 清零 mip 0 时必须保留 mip 1 内容，且同批重复图像屏障不触发 VUID 冲突
    let mip_tex = dev
        .create_texture(&TextureDescriptor {
            label: Some("vk multimip tex"),
            size: Extent3d::d2(4, 4),
            mip_level_count: 2,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::COPY_SRC
                | TextureUsages::COPY_DST
                | TextureUsages::TEXTURE_BINDING,
        })
        .expect("multimip tex");
    let mip_view = dev
        .create_texture_view(
            mip_tex,
            &TextureViewDescriptor {
                mip_level_count: Some(1),
                ..Default::default()
            },
        )
        .expect("multimip view");
    let mip1_src: [u8; 16] = [
        10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255,
    ];
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: mip_tex,
            mip_level: 1,
            origin: Origin3d::ZERO,
        },
        &mip1_src,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 8,
            rows_per_image: None,
        },
        Extent3d::d2(2, 2),
    )
    .expect("upload mip1");
    let mip1_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("vk mip1 readback"),
            size: 512,
            usage: BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        })
        .expect("mip1 buf");
    let mut rec_mip = dev.create_command_recorder(Some("vk multimip clear and barrier"));
    rec_mip.begin_render_pass(&RenderPassDescriptor {
        label: Some("vk clear mip0"),
        color_attachments: &[ColorAttachment {
            view: mip_view,
            load_op: LoadOp::Clear(ClearColor::BLACK),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::AlphaBearing,
    });
    rec_mip.end_render_pass();
    rec_mip.resource_barrier(&[
        ResourceBarrier {
            resource: BarrierResource::Texture(mip_tex),
            before: ResourceState::RenderTarget,
            after: ResourceState::ShaderResource,
        },
        ResourceBarrier {
            resource: BarrierResource::Texture(mip_tex),
            before: ResourceState::ShaderResource,
            after: ResourceState::CopySource,
        },
    ]);
    rec_mip.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: mip_tex,
            mip_level: 1,
            origin: Origin3d::ZERO,
        },
        mip1_buf,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: None,
        },
        Extent3d::d2(2, 2),
    );
    dev.submit(dev.finish_recorder(rec_mip))
        .expect("submit multimip");
    let mip1_out = dev.readback_buffer(mip1_buf, 0, 8).expect("read mip1");
    assert_eq!(&mip1_out[..8], &mip1_src[..8]);

    // 别名激活后写入 mip 1 再经 `clear_resource` 清零 mip 0，须保持 mip 1 完整且清除后同步到附件布局
    let src2 = dev
        .create_texture(&TextureDescriptor {
            label: Some("vk mip1 copy src"),
            size: Extent3d::d2(2, 2),
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
        })
        .expect("src2");
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: src2,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        &mip1_src,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 8,
            rows_per_image: None,
        },
        Extent3d::d2(2, 2),
    )
    .expect("upload src2");
    let mut rec_alias = dev.create_command_recorder(Some("vk alias multimip clear_resource"));
    rec_alias.aliasing_barrier(&[AliasingBarrier {
        before: None,
        after: mip_tex,
        heap_class: TransientHeapClass::RtDsTexturesOnly,
        first_use: TransientFirstUseOp::Clear,
    }]);
    rec_alias.copy_texture_region(
        TextureCopyOrigin {
            texture: src2,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        TextureCopyOrigin {
            texture: mip_tex,
            mip_level: 1,
            origin: Origin3d::ZERO,
        },
        Extent3d::d2(2, 2),
    );
    rec_alias.clear_resource(mip_view, ClearColor::WHITE);
    rec_alias.resource_barrier(&[ResourceBarrier {
        resource: BarrierResource::Texture(mip_tex),
        before: ResourceState::RenderTarget,
        after: ResourceState::ShaderResource,
    }]);
    rec_alias.copy_texture_to_buffer(
        TextureCopyOrigin {
            texture: mip_tex,
            mip_level: 1,
            origin: Origin3d::ZERO,
        },
        mip1_buf,
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 256,
            rows_per_image: None,
        },
        Extent3d::d2(2, 2),
    );
    dev.submit(dev.finish_recorder(rec_alias))
        .expect("submit alias multimip");
    let mip1_after_alias = dev
        .readback_buffer(mip1_buf, 0, 8)
        .expect("read mip1 alias");
    assert_eq!(&mip1_after_alias[..8], &mip1_src[..8]);
    let mip0_after_clear = dev
        .readback_texture(mip_tex, Extent3d::d2(4, 4), TextureFormat::Rgba8Unorm)
        .expect("read mip0 clear");
    assert_eq!(mip0_after_clear.pixel_4(0, 0), Some([255, 255, 255, 255]));

    dev.destroy_texture(src2);
    dev.destroy_buffer(mip1_buf);
    dev.destroy_texture_view(mip_view);
    dev.destroy_texture(mip_tex);
    dev.destroy_texture_view(view);
    dev.destroy_texture(tex);
    dev.destroy_buffer(buf);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}
