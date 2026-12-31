//! DX12 读写存储缓冲（RAW UAV）、同资源读写冲突门禁与 `readback_buffer` 回归测试。

use zenui_gpu::{
    BindGroupDescriptor, BindSlotEntry, BindSlotResource, BindingSlotKind, BufferDescriptor,
    BufferUsages, CommandRecorder, ComputePassDescriptor, ComputePipelineDescriptor, DeviceRequest,
    GpuError, LiveResourceCounts, RenderBackend, RenderDevice, ShaderModuleDescriptor,
    ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor, StaticBindSlotEntry,
};

use crate::{Dx12Backend, Dx12DeviceOptions};

fn warp_device() -> crate::Dx12Device {
    let backend = Dx12Backend::with_options(Dx12DeviceOptions::default());
    backend
        .create_headless_device(&DeviceRequest {
            force_fallback_adapter: true,
            ..Default::default()
        })
        .expect("WARP DX12 device")
}

#[test]
fn dx12_readback_buffer_roundtrip_and_invalid_slice_guards() {
    let dev = warp_device();
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);

    let buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("uav readback buf"),
            size: 64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        })
        .expect("create storage buffer");
    let payload: Vec<u8> = (0u8..64)
        .map(|i| i.wrapping_mul(3).wrapping_add(7))
        .collect();
    dev.write_buffer(buf, 0, &payload).expect("write_buffer");

    let full = dev.readback_buffer(buf, 0, 64).expect("readback full");
    assert_eq!(full, payload);

    let slice = dev.readback_buffer(buf, 16, 20).expect("readback slice");
    assert_eq!(slice, payload[16..36]);

    // 越界、非 4 字节对齐与缺少 COPY_SRC 必须闭环拒收
    assert!(matches!(
        dev.readback_buffer(buf, 48, 32),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.readback_buffer(buf, 1, 3),
        Err(GpuError::InvalidDescriptor { .. })
    ));
    assert!(matches!(
        dev.readback_buffer(buf, 0, 0),
        Ok(v) if v.is_empty()
    ));

    let no_copy = dev
        .create_buffer(&BufferDescriptor {
            label: Some("no copy src"),
            size: 32,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("create no copy");
    assert!(matches!(
        dev.readback_buffer(no_copy, 0, 16),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    dev.destroy_buffer(no_copy);
    dev.destroy_buffer(buf);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn dx12_storage_uav_rejects_same_buffer_srv_uav_hazard_and_fixed_heap_uav() {
    let dev = warp_device();
    let cs_dxil = include_bytes!("../../render/shaders/aot/dxil/canvas_cull.cs_cull.dxil");

    // 1) 固定态 UPLOAD 缓冲不得绑定为读写 StorageBuffer (UAV)
    let upload_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("upload fixed"),
            size: 64,
            usage: BufferUsages::MAP_WRITE | BufferUsages::STORAGE,
        })
        .expect("upload buf");
    let uav_bgl = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("single uav"),
            entries: &[StaticBindSlotEntry {
                binding: 0,
                visibility: ShaderStageFlags::COMPUTE,
                kind: BindingSlotKind::StorageBuffer { min_size: 4 },
            }],
        })
        .expect("uav bgl");
    assert!(matches!(
        dev.create_bind_group(&BindGroupDescriptor {
            label: Some("bad upload uav"),
            layout: uav_bgl,
            entries: &[BindSlotEntry {
                binding: 0,
                resource: BindSlotResource::Buffer {
                    buffer: upload_buf,
                    offset: 0,
                    size: Some(64),
                },
            }],
        }),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    // 2) 同一缓冲在单次计算派发中同时绑定为 ReadOnlyStorageBuffer (SRV) 与 StorageBuffer (UAV) 必须被读写冲突门禁拦截
    let cull_bgl = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("canvas cull hazard bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: false,
                        min_size: 48,
                    },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 32 },
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::StorageBuffer { min_size: 4 },
                },
                StaticBindSlotEntry {
                    binding: 3,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::StorageBuffer { min_size: 144 },
                },
            ],
        })
        .expect("cull bgl");
    let pipe = dev
        .create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("canvas_cull hazard pipe"),
            bind_slot_layouts: &[cull_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("canvas_cull"),
                source: ShaderSourcePayload::Dxil(cs_dxil.as_slice()),
                vertex_entry: None,
                fragment_entry: None,
                compute_entry: Some("cs_cull"),
                sha256: None,
            },
        })
        .expect("compute pso");
    let ubo = dev
        .create_buffer(&BufferDescriptor {
            label: Some("ubo"),
            size: 256,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        })
        .expect("ubo");
    let aliased_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("aliased srv+uav"),
            size: 256,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        })
        .expect("aliased buf");
    let quads_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("quads"),
            size: 256,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        })
        .expect("quads");
    let hazard_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("hazard bg"),
            layout: cull_bgl,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer: ubo,
                        offset: 0,
                        size: Some(48),
                    },
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Buffer {
                        buffer: aliased_buf,
                        offset: 0,
                        size: Some(256),
                    },
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Buffer {
                        buffer: aliased_buf,
                        offset: 0,
                        size: Some(256),
                    },
                },
                BindSlotEntry {
                    binding: 3,
                    resource: BindSlotResource::Buffer {
                        buffer: quads_buf,
                        offset: 0,
                        size: Some(256),
                    },
                },
            ],
        })
        .expect("hazard bg");

    let mut rec = dev.create_command_recorder(Some("hazard rec"));
    rec.begin_compute_pass(&ComputePassDescriptor { label: Some("cs") });
    rec.set_compute_pipeline(pipe);
    rec.set_bind_slots(0, hazard_bg, &[]);
    rec.dispatch(1, 1, 1);
    rec.end_compute_pass();
    assert!(matches!(
        dev.submit(dev.finish_recorder(rec)),
        Err(GpuError::InvalidDescriptor { .. })
    ));

    dev.destroy_bind_group(hazard_bg);
    dev.destroy_buffer(quads_buf);
    dev.destroy_buffer(aliased_buf);
    dev.destroy_buffer(ubo);
    dev.destroy_compute_pipeline(pipe);
    dev.destroy_bind_slot_layout(cull_bgl);
    dev.destroy_bind_slot_layout(uav_bgl);
    dev.destroy_buffer(upload_buf);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}

#[test]
fn dx12_consecutive_cross_submit_uav_dispatches_serialize_deterministically() {
    let dev = warp_device();
    let cs_dxil = include_bytes!("../../render/shaders/aot/dxil/canvas_cull.cs_cull.dxil");

    let bgl = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("cross-submit uav bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: false,
                        min_size: 48,
                    },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 32 },
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::StorageBuffer { min_size: 4 },
                },
                StaticBindSlotEntry {
                    binding: 3,
                    visibility: ShaderStageFlags::COMPUTE,
                    kind: BindingSlotKind::StorageBuffer { min_size: 144 },
                },
            ],
        })
        .expect("bgl");
    let pipe = dev
        .create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("cross-submit uav pipe"),
            bind_slot_layouts: &[bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("canvas_cull"),
                source: ShaderSourcePayload::Dxil(cs_dxil.as_slice()),
                vertex_entry: None,
                fragment_entry: None,
                compute_entry: Some("cs_cull"),
                sha256: None,
            },
        })
        .expect("pipe");

    let make_ubo = |cam_x: f32| -> Vec<u8> {
        let mut bytes = Vec::with_capacity(48);
        for v in [cam_x, 0.0f32, 1.0, 1.0, 200.0, 200.0, 0.0, 0.0] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for v in [1u32, 0, 0, 0] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes
    };
    let ubo_vis = dev
        .create_buffer(&BufferDescriptor {
            label: Some("ubo visible"),
            size: 256,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        })
        .expect("ubo_vis");
    dev.write_buffer(ubo_vis, 0, &make_ubo(0.0))
        .expect("write ubo_vis");
    let ubo_culled = dev
        .create_buffer(&BufferDescriptor {
            label: Some("ubo culled"),
            size: 256,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        })
        .expect("ubo_culled");
    dev.write_buffer(ubo_culled, 0, &make_ubo(1000.0))
        .expect("write ubo_culled");

    // 单个启用节点 (10..50, 10..50)，alpha = 255，flags bit 0 = 1。
    let mut node_bytes = Vec::with_capacity(32);
    for v in [10.0f32, 10.0, 40.0, 40.0, 0.0] {
        node_bytes.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0xFFFF_FFFFu32, 0, 1] {
        node_bytes.extend_from_slice(&v.to_le_bytes());
    }
    let nodes = dev
        .create_buffer(&BufferDescriptor {
            label: Some("nodes"),
            size: 64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("nodes");
    dev.write_buffer(nodes, 0, &node_bytes)
        .expect("write nodes");

    let out_vis = dev
        .create_buffer(&BufferDescriptor {
            label: Some("out_vis uav"),
            size: 16,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        })
        .expect("out_vis");
    let out_quads = dev
        .create_buffer(&BufferDescriptor {
            label: Some("out_quads uav"),
            size: 256,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        })
        .expect("out_quads");

    let make_bg = |label: &'static str, ubo: zenui_gpu::BufferId| {
        dev.create_bind_group(&BindGroupDescriptor {
            label: Some(label),
            layout: bgl,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer: ubo,
                        offset: 0,
                        size: Some(48),
                    },
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Buffer {
                        buffer: nodes,
                        offset: 0,
                        size: Some(32),
                    },
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Buffer {
                        buffer: out_vis,
                        offset: 0,
                        size: Some(4),
                    },
                },
                BindSlotEntry {
                    binding: 3,
                    resource: BindSlotResource::Buffer {
                        buffer: out_quads,
                        offset: 0,
                        size: Some(144),
                    },
                },
            ],
        })
        .expect("bg")
    };
    let bg_vis = make_bg("bg visible", ubo_vis);
    let bg_culled = make_bg("bg culled", ubo_culled);

    // 背靠背跨提交 UAV 写（无中间非 UAV 过渡）：先可见 -> 再剔除，最终必须确定性观测到第二次提交结果。
    for bg in [bg_vis, bg_culled] {
        let mut rec = dev.create_command_recorder(Some("uav step"));
        rec.begin_compute_pass(&ComputePassDescriptor { label: Some("cs") });
        rec.set_compute_pipeline(pipe);
        rec.set_bind_slots(0, bg, &[]);
        rec.dispatch(1, 1, 1);
        rec.end_compute_pass();
        dev.submit(dev.finish_recorder(rec)).expect("submit uav");
    }

    let vis_back = dev.readback_buffer(out_vis, 0, 4).expect("readback vis");
    assert_eq!(u32::from_le_bytes(vis_back.try_into().expect("4 bytes")), 0);
    let quad_back = dev
        .readback_buffer(out_quads, 0, 16)
        .expect("readback quad bounds");
    let x1 = f32::from_le_bytes(quad_back[8..12].try_into().expect("4 bytes"));
    assert!(x1 < 0.0, "culled quad must emit degenerate negative bounds");

    // 再背靠背跨提交从剔除切回可见，校验连续 UAV->UAV 写入严格有序。
    for bg in [bg_culled, bg_vis] {
        let mut rec = dev.create_command_recorder(Some("uav step 2"));
        rec.begin_compute_pass(&ComputePassDescriptor { label: Some("cs") });
        rec.set_compute_pipeline(pipe);
        rec.set_bind_slots(0, bg, &[]);
        rec.dispatch(1, 1, 1);
        rec.end_compute_pass();
        dev.submit(dev.finish_recorder(rec)).expect("submit uav 2");
    }
    let vis_back2 = dev.readback_buffer(out_vis, 0, 4).expect("readback vis 2");
    assert_eq!(
        u32::from_le_bytes(vis_back2.try_into().expect("4 bytes")),
        1
    );

    dev.destroy_bind_group(bg_culled);
    dev.destroy_bind_group(bg_vis);
    dev.destroy_buffer(out_quads);
    dev.destroy_buffer(out_vis);
    dev.destroy_buffer(nodes);
    dev.destroy_buffer(ubo_culled);
    dev.destroy_buffer(ubo_vis);
    dev.destroy_compute_pipeline(pipe);
    dev.destroy_bind_slot_layout(bgl);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}
