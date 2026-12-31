//! DX12 并发 PSO 编译、按 LUID 分桶目录缓存 v2、去抖异步刷盘与懒初始化动态采样器测试。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use zenui_gpu::{
    AddressMode, AotShaderPayload, BindingSlotKind, BlendMode, ColorTargetState, ColorWrites,
    ComputePipelineDescriptor, DeviceRequest, FilterMode, LiveResourceCounts, PrimitiveTopology,
    PsoCacheKey, PsoCachePolicy, RenderBackend, RenderDevice, RenderPipelineDescriptor,
    SamplerDescriptor, ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, TextureFormat, VertexAttribute,
    VertexBufferLayout, VertexFormat, VertexStepMode, compute_sha256,
};

use crate::tests::load_dxil;
use crate::{Dx12Backend, Dx12DeviceOptions, PSO_CACHE_SCHEMA_VERSION, decode_pso_cache_file};

static NEXT_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

fn unique_temp_dir(tag: &str) -> std::path::PathBuf {
    let seq = NEXT_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("zenui-dx12-{tag}-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn dx12_directory_pso_cache_v2_parallel_compile_and_async_flush() {
    let dir = unique_temp_dir("pso-par");
    let policy = PsoCachePolicy {
        bypass_on_fallback: false,
        atomic_persist: true,
        rebuild_on_mismatch: true,
    };
    let opts = Dx12DeviceOptions {
        shader_bundle_sha256: [0xEE; 32],
        pso_cache_policy: policy,
        pso_cache_path: None,
        pso_cache_dir: Some(dir.clone()),
    };
    let req = DeviceRequest {
        force_fallback_adapter: true,
        ..Default::default()
    };

    let vs_clear = load_dxil("sdf_clear.vs_clear.dxil");
    let ps_clear = load_dxil("sdf_clear.fs_clear.dxil");
    let cs_cull = load_dxil("canvas_cull.cs_cull.dxil");
    let vs_sha = compute_sha256(&vs_clear);
    let ps_sha = compute_sha256(&ps_clear);
    let cs_sha = compute_sha256(&cs_cull);

    let dev1 = Dx12Backend::with_options(opts.clone())
        .create_headless_device(&req)
        .expect("dev1");
    let hw = dev1.hardware_ids();
    let expected_file = dir.join(format!(
        "dx12-{:016x}-v{}.bin",
        hw.adapter_luid, PSO_CACHE_SCHEMA_VERSION
    ));
    assert_eq!(PSO_CACHE_SCHEMA_VERSION, 2);
    assert_eq!(
        dev1.inner.pso_runtime.cache_path(),
        Some(expected_file.clone())
    );
    assert!(!dev1.inner.pso_runtime.loaded_from_disk());

    let gfx_layout = dev1
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("gfx g0"),
            entries: &[StaticBindSlotEntry {
                binding: 0,
                visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                kind: BindingSlotKind::UniformBuffer {
                    dynamic_offset: false,
                    min_size: 96,
                },
            }],
        })
        .expect("gfx layout");
    let cmp_layout = dev1
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("cmp g0"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: false,
                        min_size: 64,
                    },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 16 },
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::StorageBuffer { min_size: 16 },
                },
                StaticBindSlotEntry {
                    binding: 3,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::StorageBuffer { min_size: 16 },
                },
            ],
        })
        .expect("cmp layout");

    // 4 个并发线程同时创建不同目标格式图形 PSO（含重复名去重）与计算 PSO，验证无锁编译与 `stored_names` 去重。
    let formats = [
        TextureFormat::Rgba8Unorm,
        TextureFormat::Bgra8Unorm,
        TextureFormat::Rgba16Float,
        TextureFormat::Rgba8Unorm,
    ];
    let (gfx_ids, cmp_id) = std::thread::scope(|s| {
        let gfx_handles: Vec<_> = formats
            .iter()
            .enumerate()
            .map(|(idx, &format)| {
                let dev_ref = &dev1;
                let vs = &vs_clear;
                let ps = &ps_clear;
                s.spawn(move || {
                    dev_ref
                        .create_render_pipeline(&RenderPipelineDescriptor {
                            label: Some(if idx == 3 { "dup_clear" } else { "par_clear" }),
                            bind_slot_layouts: &[gfx_layout],
                            root_constants_bytes: 0,
                            shader: ShaderModuleDescriptor {
                                label: None,
                                source: ShaderSourcePayload::Aot(AotShaderPayload {
                                    name: "sdf_clear",
                                    dxil_vs: Some(vs),
                                    dxil_vs_sha256: Some(vs_sha),
                                    dxil_ps: Some(ps),
                                    dxil_ps_sha256: Some(ps_sha),
                                    dxil_cs: None,
                                    dxil_cs_sha256: None,
                                    msl: None,
                                    spirv: None,
                                    wgsl: None,
                                }),
                                vertex_entry: Some("vs_clear"),
                                fragment_entry: Some("fs_clear"),
                                compute_entry: None,
                                sha256: None,
                            },
                            vertex_buffers: &[],
                            topology: PrimitiveTopology::TriangleList,
                            color_targets: &[ColorTargetState {
                                format,
                                blend: BlendMode::Replace,
                                write_mask: ColorWrites::ALL,
                            }],
                            depth_stencil: None,
                        })
                        .expect("parallel graphics pso")
                })
            })
            .collect();
        let cmp = dev1
            .create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some("par_cull"),
                bind_slot_layouts: &[cmp_layout],
                root_constants_bytes: 0,
                shader: ShaderModuleDescriptor {
                    label: None,
                    source: ShaderSourcePayload::Aot(AotShaderPayload {
                        name: "canvas_cull",
                        dxil_vs: None,
                        dxil_vs_sha256: None,
                        dxil_ps: None,
                        dxil_ps_sha256: None,
                        dxil_cs: Some(&cs_cull),
                        dxil_cs_sha256: Some(cs_sha),
                        msl: None,
                        spirv: None,
                        wgsl: None,
                    }),
                    vertex_entry: None,
                    fragment_entry: None,
                    compute_entry: Some("cs_cull"),
                    sha256: None,
                },
            })
            .expect("parallel compute pso");
        let ids: Vec<_> = gfx_handles.into_iter().map(|h| h.join().unwrap()).collect();
        (ids, cmp)
    });

    // 验证后台去抖异步刷盘线程自动落盘（无需显式调用 `flush_pso_cache_to_disk`）。
    let deadline = Instant::now() + Duration::from_secs(5);
    while !expected_file.is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        expected_file.is_file(),
        "async debounce flush worker should persist {}",
        expected_file.display()
    );

    // 校验 v2 文件头中 `shader_bundle_sha256` 固定置零且能精确解码。
    let disk_bytes = std::fs::read(&expected_file).expect("read persisted v2 cache");
    let expected_key = PsoCacheKey {
        adapter_luid: hw.adapter_luid,
        vendor_id: hw.vendor_id,
        device_id: hw.device_id,
        subsys_id: hw.subsys_id,
        revision: hw.revision,
        driver_version: hw.driver_version,
        shader_bundle_sha256: [0u8; 32],
        root_sig_hash: [0u8; 32],
        pso_desc_hash: [0u8; 32],
        schema_version: PSO_CACHE_SCHEMA_VERSION,
    };
    let (hdr, blob) = decode_pso_cache_file(&disk_bytes, &expected_key).expect("decode v2 header");
    assert_eq!(hdr.key.shader_bundle_sha256, [0u8; 32]);
    assert!(!blob.is_empty());

    for id in gfx_ids {
        dev1.destroy_render_pipeline(id);
    }
    dev1.destroy_compute_pipeline(cmp_id);
    dev1.destroy_bind_slot_layout(cmp_layout);
    dev1.destroy_bind_slot_layout(gfx_layout);
    assert_eq!(dev1.live_resource_counts(), LiveResourceCounts::ZERO);
    drop(dev1);

    // 即使 options 传入不同的 `shader_bundle_sha256`，v2 目录缓存仍应命中已有磁盘库。
    let mut opts2 = opts;
    opts2.shader_bundle_sha256 = [0x11; 32];
    let dev2 = Dx12Backend::with_options(opts2)
        .create_headless_device(&req)
        .expect("dev2");
    assert!(dev2.inner.pso_runtime.loaded_from_disk());
    assert!(!dev2.flush_pso_cache_to_disk().expect("clean reload flush"));
    drop(dev2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dx12_forged_aot_sha256_cannot_collide_and_dynamic_samplers_init_lazily() {
    let dir = unique_temp_dir("forged-sha");
    let dev = Dx12Backend::with_options(Dx12DeviceOptions {
        shader_bundle_sha256: [0u8; 32],
        pso_cache_policy: PsoCachePolicy {
            bypass_on_fallback: false,
            atomic_persist: true,
            rebuild_on_mismatch: true,
        },
        pso_cache_path: None,
        pso_cache_dir: Some(dir.clone()),
    })
    .create_headless_device(&DeviceRequest {
        force_fallback_adapter: true,
        ..Default::default()
    })
    .expect("warp dev");

    let vs_quad = load_dxil("sdf_quad.vs_quad.dxil");
    let ps_quad = load_dxil("sdf_quad.fs_quad.dxil");
    let vs_dashed = load_dxil("sdf_quad_dashed.vs_quad.dxil");
    let ps_dashed = load_dxil("sdf_quad_dashed.fs_quad.dxil");
    let layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("sdf vp bgl"),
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
        .expect("layout");
    let quad_attrs: [VertexAttribute; 9] = [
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
        VertexAttribute {
            format: VertexFormat::Float32x4,
            offset: 112,
            shader_location: 7,
        },
        VertexAttribute {
            format: VertexFormat::Uint32x4,
            offset: 128,
            shader_location: 8,
        },
    ];
    let quad_vb = [VertexBufferLayout {
        array_stride: 144,
        step_mode: VertexStepMode::Instance,
        attributes: &quad_attrs,
    }];

    // 故意为两份完全共享布局/顶点格式但字节码不同的合法 DXIL 填入完全相同的伪造预计算 SHA-256；
    // DXBC 头部 16 字节零售校验和与字节长度仍保证缓存键互异，两条管线均须成功写入 `ID3D12PipelineLibrary1`。
    let forged = [0x42; 32];
    let p1 = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("forged_quad"),
            bind_slot_layouts: &[layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: None,
                source: ShaderSourcePayload::Aot(AotShaderPayload {
                    name: "quad",
                    dxil_vs: Some(&vs_quad),
                    dxil_vs_sha256: Some(forged),
                    dxil_ps: Some(&ps_quad),
                    dxil_ps_sha256: Some(forged),
                    dxil_cs: None,
                    dxil_cs_sha256: None,
                    msl: None,
                    spirv: None,
                    wgsl: None,
                }),
                vertex_entry: Some("vs_quad"),
                fragment_entry: Some("fs_quad"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &quad_vb,
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("quad pipeline");
    let p2 = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("forged_dashed"),
            bind_slot_layouts: &[layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: None,
                source: ShaderSourcePayload::Aot(AotShaderPayload {
                    name: "quad_dashed",
                    dxil_vs: Some(&vs_dashed),
                    dxil_vs_sha256: Some(forged),
                    dxil_ps: Some(&ps_dashed),
                    dxil_ps_sha256: Some(forged),
                    dxil_cs: None,
                    dxil_cs_sha256: None,
                    msl: None,
                    spirv: None,
                    wgsl: None,
                }),
                vertex_entry: Some("vs_quad"),
                fragment_entry: Some("fs_quad"),
                compute_entry: None,
                sha256: None,
            },
            vertex_buffers: &quad_vb,
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format: TextureFormat::Rgba8Unorm,
                blend: BlendMode::PremultipliedSrcOver,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("dashed pipeline");
    assert_ne!(p1, p2);
    assert_eq!(
        dev.inner.pso_runtime.stored_count(),
        2,
        "distinct DXIL bytecodes with identical forged SHA-256 must map to distinct PSO library names"
    );
    // 同步刷盘屏障无论由后台 250ms 去抖线程还是本次显式调用落盘，返回后文件必已原子落盘且可完整解码。
    let _ = dev.flush_pso_cache_to_disk().expect("flush");
    let cache_file = dev.inner.pso_runtime.cache_path().expect("cache path");
    assert!(
        cache_file.is_file(),
        "cache file must be durably present after synchronous flush: {}",
        cache_file.display()
    );
    let hw = dev.hardware_ids();
    let expected_key = PsoCacheKey {
        adapter_luid: hw.adapter_luid,
        vendor_id: hw.vendor_id,
        device_id: hw.device_id,
        subsys_id: hw.subsys_id,
        revision: hw.revision,
        driver_version: hw.driver_version,
        shader_bundle_sha256: [0u8; 32],
        root_sig_hash: [0u8; 32],
        pso_desc_hash: [0u8; 32],
        schema_version: PSO_CACHE_SCHEMA_VERSION,
    };
    let disk_bytes = std::fs::read(&cache_file).expect("read flushed v2 cache");
    let (_, blob) = decode_pso_cache_file(&disk_bytes, &expected_key).expect("decode flushed v2");
    assert!(!blob.is_empty());

    // 验证取消启动期 2..2048 预填充循环后，动态非规范采样器仍可按需懒初始化并干净回收。
    let dyn_sampler = dev
        .create_sampler(&SamplerDescriptor {
            label: Some("dynamic repeat linear"),
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::MirrorRepeat,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Linear,
        })
        .expect("dynamic sampler");
    dev.destroy_sampler(dyn_sampler);
    dev.destroy_render_pipeline(p2);
    dev.destroy_render_pipeline(p1);
    dev.destroy_bind_slot_layout(layout);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
    drop(dev);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dx12_concurrent_explicit_flushes_synchronize_on_io_barrier() {
    let dir = unique_temp_dir("flush-barrier");
    let dev = Dx12Backend::with_options(Dx12DeviceOptions {
        shader_bundle_sha256: [0u8; 32],
        pso_cache_policy: PsoCachePolicy {
            bypass_on_fallback: false,
            atomic_persist: true,
            rebuild_on_mismatch: true,
        },
        pso_cache_path: None,
        pso_cache_dir: Some(dir.clone()),
    })
    .create_headless_device(&DeviceRequest {
        force_fallback_adapter: true,
        ..Default::default()
    })
    .expect("warp dev");

    let vs_clear = load_dxil("sdf_clear.vs_clear.dxil");
    let ps_clear = load_dxil("sdf_clear.fs_clear.dxil");
    let layout = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("barrier layout"),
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
    let pso = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("barrier_clear"),
            bind_slot_layouts: &[layout],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: None,
                source: ShaderSourcePayload::DxilGraphics {
                    vertex: &vs_clear,
                    fragment: Some(&ps_clear),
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

    let cache_file = dev.inner.pso_runtime.cache_path().expect("cache path");
    // 4 个线程并发调用 `flush_pso_cache_to_disk()`：每个返回 `Ok(_)` 的线程返回瞬间均须立即可见磁盘文件
    // （`io_lock -> library` 屏障禁止出现“某线程提前返回 `Ok(false)` 而文件尚未重命名落盘”的窗口）。
    std::thread::scope(|s| {
        for _ in 0..4 {
            let dev_ref = &dev;
            let path_ref = &cache_file;
            s.spawn(move || {
                let _ = dev_ref.flush_pso_cache_to_disk().expect("flush");
                assert!(
                    path_ref.is_file(),
                    "every thread returning from flush_pso_cache_to_disk must observe durable file"
                );
            });
        }
    });

    dev.destroy_render_pipeline(pso);
    dev.destroy_bind_slot_layout(layout);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
    drop(dev);
    let _ = std::fs::remove_dir_all(&dir);
}
