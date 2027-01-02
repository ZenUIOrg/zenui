//! Stage 3C-1 离线多后端 AOT 着色器管线完整性与运行期消费回归测试。
//!
//! 覆盖：
//! - 全部 28 份离线 AOT 生产着色器（58 份 DXIL 入口 + 28 份 MSL 2.3 + 28 份 SPIR-V 1.3）
//!   的清单一致性、`BUNDLE_SHA256`、逐文件 SHA-256、DXBC 零售校验和（拒收 `BYPASS`/`PREVIEW_BYPASS`）、
//!   `PSV0` 采样器空间与 `ByteAddressBuffer` RAW SRV 约束、MSL 2.3 入口名以及 SPIR-V 1.3 魔数；
//! - 多片元入口着色器（`isolation_blend`）`payload_for_entries` 精确分流；
//! - 当前平台 [`PlatformDevice`]（Windows 为 `Dx12Device`，非 Windows 为过渡 `WgpuDevice`）直接通过
//!   `ShaderSourcePayload::Aot(...)` 编译绘制并严格回收全部 GPU 资源，同时对不合法载荷返回明确错误而绝不 panic。

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use zenui_gpu::{
    AotShaderPayload, BindGroupDescriptor, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BlendMode, BufferDescriptor, BufferUsages, ClearColor, ColorAttachment,
    ColorTargetState, ColorWrites, CommandRecorder, Extent3d, GpuError, LiveResourceCounts, LoadOp,
    PrimitiveTopology, RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor,
    SAMPLER_HEAP_SLOT_LINEAR_CLAMP, SAMPLER_HEAP_SLOT_NEAREST_CLAMP,
    SAMPLER_HEAP_SLOT_TRILINEAR_CLAMP, ShaderModuleDescriptor, ShaderSourcePayload,
    ShaderStageFlags, StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, TargetOpacityClass,
    TextureDescriptor, TextureFormat, TextureUsages, TextureViewDescriptor, compute_sha256,
    format_sha256_hex, validate_dxbc_container,
};
use zenui_render::gpu::aot_shaders;

use super::context;

fn normalize_lf(s: &str) -> String {
    if s.contains('\r') {
        s.replace("\r\n", "\n")
    } else {
        s.to_owned()
    }
}

/// 轻量校验 DXIL `PSV0` 块不含 `space=1` 比较采样器堆，并返回 `(sampler_heaps, raw_srvs)` 计数。
fn audit_psv0(bytes: &[u8], label: &str) -> (u32, u32) {
    assert!(bytes.len() >= 32, "{label}: DXBC too short");
    let part_count = u32::from_le_bytes(bytes[28..32].try_into().unwrap()) as usize;
    let mut psv = None;
    for i in 0..part_count {
        let off = u32::from_le_bytes(bytes[32 + i * 4..36 + i * 4].try_into().unwrap()) as usize;
        let len = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
        if &bytes[off..off + 4] == b"PSV0" {
            psv = Some(&bytes[off + 8..off + 8 + len]);
            break;
        }
    }
    let psv = psv.unwrap_or_else(|| panic!("{label}: missing PSV0 chunk"));
    let runtime_info_size = u32::from_le_bytes(psv[0..4].try_into().unwrap()) as usize;
    let res_count = u32::from_le_bytes(
        psv[4 + runtime_info_size..8 + runtime_info_size]
            .try_into()
            .unwrap(),
    ) as usize;
    if res_count == 0 {
        return (0, 0);
    }
    let bind_size = u32::from_le_bytes(
        psv[8 + runtime_info_size..12 + runtime_info_size]
            .try_into()
            .unwrap(),
    ) as usize;
    let mut samplers = 0u32;
    let mut raw_srvs = 0u32;
    for i in 0..res_count {
        let base = 12 + runtime_info_size + i * bind_size;
        let res_type = u32::from_le_bytes(psv[base..base + 4].try_into().unwrap());
        let space = u32::from_le_bytes(psv[base + 4..base + 8].try_into().unwrap());
        let lo = u32::from_le_bytes(psv[base + 8..base + 12].try_into().unwrap());
        let hi = u32::from_le_bytes(psv[base + 12..base + 16].try_into().unwrap());
        if res_type == 1 {
            assert_ne!(
                space, 1,
                "{label}: forbidden comparison sampler heap in space 1"
            );
            assert_eq!(
                (space, lo, hi),
                (0, 0, 2047),
                "{label}: sampler range must match nagaSamplerHeap[2048]"
            );
            samplers += 1;
        } else if res_type == 4 || res_type == 7 {
            raw_srvs += 1;
        }
    }
    (samplers, raw_srvs)
}

#[test]
fn stage3c1_all_28_aot_shaders_pass_manifest_dxbc_msl_and_spirv_integrity() {
    let expected_shaders = 14
        + usize::from(cfg!(feature = "dashed-borders"))
        + usize::from(cfg!(feature = "shadows")) * 3
        + usize::from(aot_shaders::HAS_SHADOW_BLUR_GL10)
        + usize::from(cfg!(any(feature = "effects", feature = "shadows"))) * 2
        + usize::from(cfg!(feature = "effects")) * 5
        + usize::from(cfg!(feature = "optical-material"))
        + usize::from(cfg!(feature = "slug-text"))
        + usize::from(cfg!(feature = "infinite-canvas"));
    assert_eq!(
        aot_shaders::ALL_SHADERS.len(),
        expected_shaders,
        "expected {expected_shaders} embedded production AOT shaders (has_gl10={})",
        aot_shaders::HAS_SHADOW_BLUR_GL10
    );

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let aot_root = manifest_dir.join("shaders").join("aot");
    let manifest_text =
        fs::read_to_string(aot_root.join("manifest.json")).expect("read shaders/aot/manifest.json");
    let bundle_hex = format_sha256_hex(&aot_shaders::BUNDLE_SHA256);
    assert!(
        manifest_text.contains(&format!("\"bundle_sha256\": \"{bundle_hex}\"")),
        "BUNDLE_SHA256 mismatch against manifest.json"
    );

    let mut seen_names = BTreeSet::new();
    let mut total_dxil = 0usize;
    let mut total_sampler_heaps = 0u32;
    let mut total_raw_srvs = 0u32;

    for shader in aot_shaders::ALL_SHADERS {
        assert!(
            seen_names.insert(shader.name),
            "duplicate shader name {}",
            shader.name
        );

        #[cfg(target_os = "windows")]
        assert!(
            shader.wgsl.is_none(),
            "{}: Windows binaries must not embed WGSL source strings",
            shader.name
        );
        #[cfg(not(target_os = "windows"))]
        {
            let wgsl = shader
                .wgsl
                .unwrap_or_else(|| panic!("{}: transitional WGSL must be present", shader.name));
            assert_eq!(
                compute_sha256(normalize_lf(wgsl).as_bytes()),
                shader.wgsl_sha256,
                "{}: embedded WGSL SHA-256 mismatch",
                shader.name
            );
        }

        // 1. DXIL: verify every entry's retail DXBC checksum, SHA-256, PSV0 contract, and platform embedding.
        let min_entries = if matches!(shader.name, "early_z_prepass" | "canvas_cull") {
            1
        } else {
            2
        };
        assert!(
            shader.dxil_entries.len() >= min_entries,
            "{}: expected at least {min_entries} DXIL entries",
            shader.name
        );
        for d in shader.dxil_entries {
            let disk_path = aot_root
                .join("dxil")
                .join(format!("{}.{}.dxil", shader.name, d.wgsl_entry));
            let disk_bytes = fs::read(&disk_path)
                .unwrap_or_else(|e| panic!("read {}: {e}", disk_path.display()));
            validate_dxbc_container(&disk_bytes).unwrap_or_else(|e| {
                panic!(
                    "{}/{}: DXBC validation failed: {e}",
                    shader.name, d.wgsl_entry
                )
            });
            assert_eq!(
                compute_sha256(&disk_bytes),
                d.dxil_sha256,
                "{}/{}: DXIL SHA-256 mismatch",
                shader.name,
                d.wgsl_entry
            );
            let (samplers, raw_srvs) =
                audit_psv0(&disk_bytes, &format!("{}/{}", shader.name, d.wgsl_entry));
            total_sampler_heaps += samplers;
            total_raw_srvs += raw_srvs;

            #[cfg(target_os = "windows")]
            assert_eq!(
                d.dxil,
                Some(disk_bytes.as_slice()),
                "{}/{}: Windows must embed exact DXIL bytes",
                shader.name,
                d.wgsl_entry
            );
            #[cfg(not(target_os = "windows"))]
            assert!(
                d.dxil.is_none(),
                "{}/{}: non-Windows builds must not bloat binary with DXIL",
                shader.name,
                d.wgsl_entry
            );
            total_dxil += 1;
        }

        // 2. MSL 2.3: verify header, entry points, and platform gating.
        let msl_path = aot_root.join("msl").join(format!("{}.msl", shader.name));
        let msl_disk = normalize_lf(
            &fs::read_to_string(&msl_path)
                .unwrap_or_else(|e| panic!("read {}: {e}", msl_path.display())),
        );
        assert!(
            msl_disk.starts_with("// language: metal2.3"),
            "{}: MSL must target metal2.3",
            shader.name
        );
        for d in shader.dxil_entries {
            assert!(
                msl_disk.contains(d.msl_entry),
                "{}: MSL missing entry `{}`",
                shader.name,
                d.msl_entry
            );
        }
        #[cfg(target_os = "macos")]
        assert_eq!(
            shader.msl.map(normalize_lf).as_deref(),
            Some(msl_disk.as_str()),
            "{}: macOS must embed exact MSL",
            shader.name
        );
        #[cfg(not(target_os = "macos"))]
        assert!(
            shader.msl.is_none(),
            "{}: non-macOS builds must not embed MSL",
            shader.name
        );

        // 3. SPIR-V 1.3: verify magic, 4-byte alignment, and platform gating.
        let spv_path = aot_root.join("spv").join(format!("{}.spv", shader.name));
        let spv_disk =
            fs::read(&spv_path).unwrap_or_else(|e| panic!("read {}: {e}", spv_path.display()));
        assert!(spv_disk.len() >= 20 && spv_disk.len() % 4 == 0);
        assert_eq!(
            &spv_disk[0..4],
            &0x0723_0203u32.to_le_bytes(),
            "{}: invalid SPIR-V magic",
            shader.name
        );
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        assert_eq!(
            shader.spirv,
            Some(spv_disk.as_slice()),
            "{}: Linux must embed exact SPIR-V",
            shader.name
        );
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        assert!(
            shader.spirv.is_none(),
            "{}: Windows/macOS must not embed SPIR-V",
            shader.name
        );
    }

    let expected_dxil = 28
        + usize::from(cfg!(feature = "dashed-borders")) * 2
        + usize::from(cfg!(feature = "shadows")) * 6
        + usize::from(aot_shaders::HAS_SHADOW_BLUR_GL10) * 2
        + usize::from(cfg!(any(feature = "effects", feature = "shadows"))) * 4
        + usize::from(cfg!(feature = "effects")) * 10
        + usize::from(cfg!(feature = "optical-material")) * 5
        + usize::from(cfg!(feature = "slug-text")) * 2
        + usize::from(cfg!(feature = "infinite-canvas"));
    assert_eq!(
        total_dxil,
        expected_dxil,
        "expected {expected_dxil} embedded VS+FS+CS DXIL entries (has_gl10={})",
        aot_shaders::HAS_SHADOW_BLUR_GL10
    );
    let min_sampler_heaps = if cfg!(all(
        feature = "effects",
        feature = "shadows",
        feature = "optical-material"
    )) {
        11
    } else {
        6
    };
    assert!(
        total_sampler_heaps >= min_sampler_heaps,
        "expected >= {min_sampler_heaps} PSV0 nagaSamplerHeap[2048] references across sampled shaders, got {total_sampler_heaps}"
    );
    assert!(
        total_raw_srvs >= 7,
        "expected >= 7 PSV0 ByteAddressBuffer RAW SRVs across clip_mask + sparse_strips, got {total_raw_srvs}"
    );

    // Multi-fragment isolation_blend must dispatch distinct DXIL per fragment entry on Windows.
    let snap = aot_shaders::ISOLATION_BLEND
        .payload_for_entries(Some("vs_iso_blend"), Some("fs_iso_blend_snapshot"));
    let direct = aot_shaders::ISOLATION_BLEND
        .payload_for_entries(Some("vs_iso_blend"), Some("fs_iso_direct"));
    assert_eq!(snap.name, "isolation_blend");
    assert_eq!(direct.name, "isolation_blend");
    #[cfg(target_os = "windows")]
    {
        assert!(snap.dxil_vs.is_some() && snap.dxil_ps.is_some());
        assert_eq!(snap.dxil_vs, direct.dxil_vs);
        assert_ne!(
            snap.dxil_ps, direct.dxil_ps,
            "isolation_blend snapshot vs direct fragment DXIL must differ"
        );
    }

    // Lock every sampled shader's manifest heap_slot against runtime NearestClamp(0)/LinearClamp(1).
    type SamplerSlotSpec = (u32, u32, u32);
    let expected_sampler_slots: &[(&str, &[SamplerSlotSpec])] = &[
        ("filter_blur", &[(0, 1, SAMPLER_HEAP_SLOT_LINEAR_CLAMP)]),
        (
            "filter_drop_shadow",
            &[(0, 1, SAMPLER_HEAP_SLOT_LINEAR_CLAMP)],
        ),
        ("filter_scale", &[(0, 1, SAMPLER_HEAP_SLOT_LINEAR_CLAMP)]),
        (
            "mask_affine_sample",
            &[(0, 1, SAMPLER_HEAP_SLOT_LINEAR_CLAMP)],
        ),
        ("mip_downsample", &[(0, 1, SAMPLER_HEAP_SLOT_LINEAR_CLAMP)]),
        (
            "optical_material",
            &[(0, 1, SAMPLER_HEAP_SLOT_LINEAR_CLAMP)],
        ),
        (
            "sdf_image",
            &[
                (1, 1, SAMPLER_HEAP_SLOT_NEAREST_CLAMP),
                (1, 2, SAMPLER_HEAP_SLOT_LINEAR_CLAMP),
                (1, 3, SAMPLER_HEAP_SLOT_TRILINEAR_CLAMP),
            ],
        ),
        ("sdf_layer", &[(1, 1, SAMPLER_HEAP_SLOT_NEAREST_CLAMP)]),
        (
            "sdf_lcd_text",
            &[
                (1, 1, SAMPLER_HEAP_SLOT_NEAREST_CLAMP),
                (1, 2, SAMPLER_HEAP_SLOT_LINEAR_CLAMP),
            ],
        ),
        (
            "sdf_shadow_blur_lut",
            &[(1, 1, SAMPLER_HEAP_SLOT_LINEAR_CLAMP)],
        ),
        (
            "sdf_sprite",
            &[
                (1, 1, SAMPLER_HEAP_SLOT_NEAREST_CLAMP),
                (1, 2, SAMPLER_HEAP_SLOT_LINEAR_CLAMP),
            ],
        ),
        (
            "sparse_strips_image",
            &[
                (2, 1, SAMPLER_HEAP_SLOT_NEAREST_CLAMP),
                (2, 2, SAMPLER_HEAP_SLOT_LINEAR_CLAMP),
                (2, 3, SAMPLER_HEAP_SLOT_TRILINEAR_CLAMP),
            ],
        ),
    ];
    for &(shader_name, expected) in expected_sampler_slots {
        let marker = format!("\"name\": \"{shader_name}\"");
        let start = manifest_text
            .find(&marker)
            .unwrap_or_else(|| panic!("manifest missing shader `{shader_name}`"));
        let rest = &manifest_text[start..];
        let samplers_start = rest
            .find("\"samplers\": [")
            .unwrap_or_else(|| panic!("manifest `{shader_name}` missing samplers block"));
        let samplers_end = rest[samplers_start..]
            .find(']')
            .map(|rel| samplers_start + rel + 1)
            .unwrap_or_else(|| panic!("manifest `{shader_name}` unterminated samplers block"));
        let block: String = rest[samplers_start..samplers_end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        for &(group, binding, heap_slot) in expected {
            let needle = format!(
                "{{ \"group\": {group}, \"binding\": {binding}, \"index_buffer_space\": 8, \"index_buffer_register\": {group}, \"heap_slot\": {heap_slot} }}"
            );
            assert!(
                block.contains(&needle),
                "shader `{shader_name}` manifest sampler mismatch: expected ({group}, {binding}) -> heap_slot {heap_slot} in:\n{block}"
            );
        }
    }
}

#[test]
fn stage3c1_platform_device_compiles_and_draws_with_aot_shader_payload_and_rejects_invalid_aot() {
    let Some(ctx) = context() else {
        return;
    };
    let dev = ctx.backend_device();
    let baseline = dev.live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    let vp_bgl: BindSlotLayoutId = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("stage3c1 vp bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: true,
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
        .expect("vp bgl");

    // 1. Negative contracts: empty Aot payload and wrong-backend shader payloads must cleanly error without panic.
    let empty_aot = AotShaderPayload {
        name: "sdf_clear_empty_aot",
        dxil_vs: None,
        dxil_vs_sha256: None,
        dxil_ps: None,
        dxil_ps_sha256: None,
        dxil_cs: None,
        dxil_cs_sha256: None,
        msl: None,
        spirv: None,
        wgsl: None,
    };
    let err_empty = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("stage3c1 empty aot"),
            bind_slot_layouts: &[vp_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("stage3c1 empty aot"),
                source: ShaderSourcePayload::Aot(empty_aot),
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
    #[cfg(target_os = "windows")]
    assert!(
        matches!(err_empty, GpuError::ShaderBundleInvalid { .. }),
        "expected ShaderBundleInvalid for DXIL-less AOT on Windows Dx12Device, got {err_empty:?}"
    );
    #[cfg(not(target_os = "windows"))]
    assert!(
        matches!(err_empty, GpuError::UnsupportedFeature { .. }),
        "expected UnsupportedFeature for WGSL-less AOT on non-Windows adapter, got {err_empty:?}"
    );

    #[cfg(target_os = "windows")]
    {
        let err_wgsl = dev
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("stage3c1 raw wgsl"),
                bind_slot_layouts: &[vp_bgl],
                root_constants_bytes: 0,
                shader: ShaderModuleDescriptor {
                    label: Some("stage3c1 raw wgsl"),
                    source: ShaderSourcePayload::Wgsl(
                        "@vertex fn vs_clear() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }",
                    ),
                    vertex_entry: Some("vs_clear"),
                    fragment_entry: None,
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
            matches!(err_wgsl, GpuError::ShaderBundleInvalid { .. }),
            "expected ShaderBundleInvalid for runtime WGSL on Windows Dx12Device, got {err_wgsl:?}"
        );
    }
    #[cfg(not(target_os = "windows"))]
    {
        let err_dxil = dev
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("stage3c1 raw dxil"),
                bind_slot_layouts: &[vp_bgl],
                root_constants_bytes: 0,
                shader: ShaderModuleDescriptor {
                    label: Some("stage3c1 raw dxil"),
                    source: ShaderSourcePayload::Dxil(&[]),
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
            matches!(err_dxil, GpuError::UnsupportedFeature { .. }),
            "expected UnsupportedFeature for raw DXIL on non-Windows adapter, got {err_dxil:?}"
        );
    }

    // 2. Positive contract: compile and render with real ShaderSourcePayload::Aot(SDF_CLEAR).
    let pipe = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("stage3c1 aot clear pipe"),
            bind_slot_layouts: &[vp_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("stage3c1 aot clear shader"),
                source: ShaderSourcePayload::Aot(aot_shaders::SDF_CLEAR.payload()),
                vertex_entry: Some("vs_clear"),
                fragment_entry: Some("fs_clear"),
                compute_entry: None,
                sha256: Some(aot_shaders::SDF_CLEAR.artifact_sha256),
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
        .expect("compile SDF_CLEAR via ShaderSourcePayload::Aot");

    let target_tex = dev
        .create_texture(&TextureDescriptor {
            label: Some("stage3c1 target"),
            size: Extent3d::d2(4, 4),
            mip_level_count: 1,
            sample_count: 1,
            dimension: zenui_gpu::TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        })
        .expect("target tex");
    let target_view = dev
        .create_texture_view(target_tex, &TextureViewDescriptor::default())
        .expect("target view");

    let dummy_mask = dev
        .create_texture(&TextureDescriptor {
            label: Some("stage3c1 mask"),
            size: Extent3d::d2(1, 1),
            mip_level_count: 1,
            sample_count: 1,
            dimension: zenui_gpu::TextureDimension::D2,
            format: TextureFormat::R8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        })
        .expect("mask tex");
    let dummy_mask_view = dev
        .create_texture_view(dummy_mask, &TextureViewDescriptor::default())
        .expect("mask view");

    let ubo = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage3c1 ubo"),
            size: 256,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        })
        .expect("ubo");
    // ViewportUniform (96 B): scale_size, params, clear_color = (0.0, 1.0, 0.5, 1.0), origin/clip, rect, depth.
    let mut ubo_bytes = [0u8; 96];
    for (i, v) in [0.5f32, 0.5, 4.0, 4.0].iter().enumerate() {
        ubo_bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    for (i, v) in [0.0f32, 1.0, 0.5, 1.0].iter().enumerate() {
        ubo_bytes[32 + i * 4..36 + i * 4].copy_from_slice(&v.to_le_bytes());
    }
    dev.write_buffer(ubo, 0, &ubo_bytes).expect("write ubo");

    let cc_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage3c1 clip chain"),
            size: 64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("cc buf");
    dev.write_buffer(cc_buf, 0, &[0_u8; 64]).expect("write cc");

    let vp_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("stage3c1 vp bg"),
            layout: vp_bgl,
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
                    resource: BindSlotResource::TextureView(dummy_mask_view),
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
        .expect("vp bg");

    let mut rec = dev.create_command_recorder(Some("stage3c1 draw"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("stage3c1 clear pass"),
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
    rec.draw(0..3, 0..1);
    rec.end_render_pass();
    let cmd = dev.finish_recorder(rec);
    dev.submit(cmd).expect("submit");
    let pixels = dev
        .readback_texture(target_tex, Extent3d::d2(4, 4), TextureFormat::Rgba8Unorm)
        .expect("readback");
    let px = pixels.pixel_4(2, 2).expect("pixel (2, 2)");
    assert_eq!(px[0], 0);
    assert_eq!(px[1], 255);
    assert!(
        (i16::from(px[2]) - 128).abs() <= 1,
        "expected ~128, got {}",
        px[2]
    );
    assert_eq!(px[3], 255);

    // Strict child-before-parent cleanup & leak check.
    dev.destroy_bind_group(vp_bg);
    dev.destroy_buffer(cc_buf);
    dev.destroy_buffer(ubo);
    dev.destroy_texture_view(dummy_mask_view);
    dev.destroy_texture(dummy_mask);
    dev.destroy_texture_view(target_view);
    dev.destroy_texture(target_tex);
    dev.destroy_render_pipeline(pipe);
    dev.destroy_bind_slot_layout(vp_bgl);
    assert_eq!(dev.live_resource_counts(), baseline);
}
