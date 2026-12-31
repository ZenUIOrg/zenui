//! `zenui-metal` 跨平台状态机、ABI、色彩/EDR、ProMotion、`MTLBinaryArchive` 与 macOS 原生回归测试。

use zenui_gpu::{
    AcquireStatus, AotBindingManifest, BindingSlotKind, ColorSpace, HlslAotBindingMap,
    MslAotEntryPointMap, MslBindingTarget, OutputColorTransformMode, PsoCacheKey, PsoCachePolicy,
    RESERVED_MSL_SIZES_BUFFER_SLOT, RESERVED_MSL_VERTEX_BUFFER_BASE, RectU32, ShaderStageFlags,
    SpirvAotBindingMap, StaticBindSlotEntry, SurfaceConfig, TextureFormat,
};

use crate::{
    CG_COLOR_SPACE_EXTENDED_LINEAR_SRGB, CG_COLOR_SPACE_SRGB, DUMMY_SIZES_BUFFER_MIN_BYTES,
    METALLIB_MAGIC, MetalArchiveDecodeError, MetalPresentPlan, MetalSurfacePresentTracker,
    ProMotionCadence, ScreenChangeTracker, ScreenNotificationKind, build_metal_slot_plan,
    decode_archive_file, encode_archive_file, map_vertex_buffer_slot, persist_archive_atomic,
    resolve_metal_layer_color_config, should_use_disk_archive, validate_metallib_container,
    validate_msl_binding_manifest, validate_msl_source,
};

#[test]
fn msl_slot_plan_reserves_vertex_range_and_sizes_buffer_slot_30() {
    let group0 = [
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
            kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 64 },
        },
        StaticBindSlotEntry {
            binding: 2,
            visibility: ShaderStageFlags::FRAGMENT,
            kind: BindingSlotKind::Texture2d { filterable: true },
        },
        StaticBindSlotEntry {
            binding: 3,
            visibility: ShaderStageFlags::FRAGMENT,
            kind: BindingSlotKind::Sampler,
        },
    ];
    let plan = build_metal_slot_plan(&[&group0]).expect("valid Metal slot plan");
    assert_eq!(plan.buffer_slots, vec![((0, 0), 0), ((0, 1), 1)]);
    assert_eq!(plan.texture_slots, vec![((0, 2), 0)]);
    assert_eq!(plan.sampler_slots, vec![((0, 3), 0)]);
    assert!(plan.needs_dummy_sizes_buffer);
    assert!(plan.dummy_sizes_buffer_bytes >= DUMMY_SIZES_BUFFER_MIN_BYTES);

    assert_eq!(
        map_vertex_buffer_slot(0).expect("slot 0"),
        RESERVED_MSL_VERTEX_BUFFER_BASE
    );
    assert_eq!(
        map_vertex_buffer_slot(9).expect("slot 9"),
        RESERVED_MSL_SIZES_BUFFER_SLOT - 1
    );
    assert!(map_vertex_buffer_slot(10).is_err());

    let mut manifest = AotBindingManifest {
        hlsl: HlslAotBindingMap::default(),
        msl_entries: vec![MslAotEntryPointMap {
            entry_point: String::from("cs_cull"),
            resources: vec![MslBindingTarget {
                group: 0,
                binding: 0,
                buffer_slot: Some(0),
                texture_slot: None,
                sampler_slot: None,
            }],
            sizes_buffer_slot: Some(RESERVED_MSL_SIZES_BUFFER_SLOT as u8),
            dummy_sizes_buffer_min_bytes: DUMMY_SIZES_BUFFER_MIN_BYTES as u32,
            immediates_buffer_slot: None,
        }],
        spirv: SpirvAotBindingMap::default(),
    };
    validate_msl_binding_manifest(&manifest).expect("valid manifest");
    manifest.msl_entries[0].dummy_sizes_buffer_min_bytes = 32;
    assert!(validate_msl_binding_manifest(&manifest).is_err());
}

#[test]
fn metallib_and_msl_source_validators_reject_corrupt_or_forbidden_inputs() {
    let mut valid_lib = vec![0u8; 32];
    valid_lib[..4].copy_from_slice(&METALLIB_MAGIC);
    validate_metallib_container(&valid_lib).expect("valid metallib header");
    assert!(validate_metallib_container(b"MTLB").is_err());
    assert!(validate_metallib_container(&[0u8; 32]).is_err());

    validate_msl_source("#include <metal_stdlib>\nusing namespace metal;\n").expect("valid MSL");
    assert!(validate_msl_source("").is_err());
    assert!(validate_msl_source("kernel void cs() {}").is_err());
    assert!(validate_msl_source("#include <metal_stdlib>\n// arrayLength").is_err());
}

#[test]
fn edr_color_config_keeps_sdr_1_to_1_and_tracks_screen_switches_and_promotion() {
    let sdr = SurfaceConfig::legacy_srgb8(1280, 720);
    let sdr_cfg = resolve_metal_layer_color_config(&sdr);
    assert_eq!(sdr_cfg.format, TextureFormat::Bgra8Unorm);
    assert!(!sdr_cfg.wants_edr);
    assert_eq!(sdr_cfg.cg_color_space_name, CG_COLOR_SPACE_SRGB);
    assert_eq!(sdr_cfg.output_mode, OutputColorTransformMode::Identity);
    assert_eq!(sdr_cfg.edr_headroom, 1.0);

    let mut edr = SurfaceConfig::legacy_srgb8(2560, 1440);
    edr.format = TextureFormat::Rgba16Float;
    edr.color_space = ColorSpace::LinearEdr;
    edr.edr_headroom = 4.0;
    let edr_cfg = resolve_metal_layer_color_config(&edr);
    assert_eq!(edr_cfg.format, TextureFormat::Rgba16Float);
    assert!(edr_cfg.wants_edr);
    assert_eq!(
        edr_cfg.cg_color_space_name,
        CG_COLOR_SPACE_EXTENDED_LINEAR_SRGB
    );
    assert_eq!(
        edr_cfg.output_mode,
        OutputColorTransformMode::MacOsLinearEdr
    );
    assert_eq!(edr_cfg.edr_headroom, 4.0);

    let mut tracker = ScreenChangeTracker::new(1.0, 2.0);
    assert!(!tracker.on_notification(
        ScreenNotificationKind::ApplicationScreenParameters,
        1.0,
        2.0
    ));
    assert!(tracker.on_notification(ScreenNotificationKind::WindowDidChangeScreen, 3.2, 2.0));
    assert_eq!(tracker.screen_epoch(), 2);
    assert_eq!(tracker.edr_headroom(), 3.2);
    assert!(tracker.take_reconfigure_needed());
    assert!(!tracker.take_reconfigure_needed());

    let promo = ProMotionCadence::promotion_120hz();
    assert_eq!(promo.select_for_activity(true).preferred_hz, 120);
    assert_eq!(promo.select_for_activity(true).frame_budget_us(), 8_333);
    assert_eq!(promo.select_for_activity(false).preferred_hz, 24);
    assert_eq!(
        ProMotionCadence::fixed_60hz()
            .select_for_activity(false)
            .preferred_hz,
        60
    );
}

#[test]
fn binary_archive_header_detects_key_or_payload_corruption_and_persists_atomically() {
    let key = PsoCacheKey {
        adapter_luid: 0x1000_0001,
        vendor_id: 0x106b,
        device_id: 0x0001,
        subsys_id: 0,
        revision: 1,
        driver_version: 1500,
        shader_bundle_sha256: [0xAB; 32],
        root_sig_hash: [0x11; 32],
        pso_desc_hash: [0x22; 32],
        schema_version: 1,
    };
    let default_policy = PsoCachePolicy::default();
    assert!(should_use_disk_archive(default_policy, false));
    assert!(!should_use_disk_archive(default_policy, true));
    let allow_fallback_policy = PsoCachePolicy {
        bypass_on_fallback: false,
        ..default_policy
    };
    assert!(should_use_disk_archive(allow_fallback_policy, true));

    let payload = b"MTLBinaryArchive-test-payload";
    let encoded = encode_archive_file(&key, payload);
    let (hdr, decoded) = decode_archive_file(&encoded, &key).expect("decode valid archive");
    assert_eq!(decoded, payload);
    assert_eq!(hdr.payload_len, payload.len() as u64);

    let mut wrong_key = key;
    wrong_key.shader_bundle_sha256[0] ^= 1;
    assert_eq!(
        decode_archive_file(&encoded, &wrong_key),
        Err(MetalArchiveDecodeError::KeyMismatch)
    );

    let mut tampered = encoded.clone();
    *tampered.last_mut().unwrap() ^= 0xFF;
    assert_eq!(
        decode_archive_file(&tampered, &key),
        Err(MetalArchiveDecodeError::ChecksumMismatch)
    );

    let dir = std::env::temp_dir().join(format!("zenui-metal-arch-{}", std::process::id()));
    let path = dir.join("cache.zmba");
    persist_archive_atomic(&path, &key, payload).expect("atomic persist");
    let disk = std::fs::read(&path).expect("read archive");
    let (_, disk_payload) = decode_archive_file(&disk, &key).expect("decode from disk");
    assert_eq!(disk_payload, payload);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn metal_present_tracker_warms_all_drawables_preserves_skipped_dirty_and_resets() {
    let mut tr = MetalSurfacePresentTracker::new(800, 600, 3);
    for _ in 0..3 {
        assert!(matches!(
            tr.plan_frame(&[RectU32::new(10, 10, 20, 20)], 16),
            MetalPresentPlan::FullFrame { .. }
        ));
        tr.commit_presented(true);
    }
    assert_eq!(tr.present_seq(), 3);
    tr.note_skipped_frame(&[RectU32::new(790, 590, 50, 50)]);
    match tr.plan_frame(&[RectU32::new(0, 0, 10, 10)], 16) {
        MetalPresentPlan::Partial { dirty_rects, .. } => {
            assert_eq!(
                dirty_rects,
                vec![RectU32::new(790, 590, 10, 10), RectU32::new(0, 0, 10, 10)]
            );
        }
        other => panic!("expected partial plan, got {other:?}"),
    }
    assert_eq!(
        MetalSurfacePresentTracker::normalize_drawable_acquire(false, false),
        AcquireStatus::Timeout
    );
    assert_eq!(
        MetalSurfacePresentTracker::normalize_drawable_acquire(true, true),
        AcquireStatus::Outdated
    );
    tr.reset_on_reconfigure(1024, 768);
    assert!(matches!(
        tr.plan_frame(&[RectU32::new(0, 0, 10, 10)], 16),
        MetalPresentPlan::FullFrame { .. }
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_metal_headless_device_compute_and_zero_leak_smoke() {
    use zenui_gpu::{
        BindGroupDescriptor, BindSlotEntry, BindSlotResource, BufferDescriptor, BufferUsages,
        CommandRecorder, ComputePassDescriptor, ComputePipelineDescriptor, DeviceRequest,
        LiveResourceCounts, RenderBackend, RenderDevice, ShaderModuleDescriptor,
        ShaderSourcePayload, StaticBindLayoutDescriptor,
    };

    let backend = crate::MetalBackend::new();
    let Ok(dev) = backend.create_headless_device(&DeviceRequest::default()) else {
        // Headless CI VM without Metal GPU adapter skips gracefully.
        return;
    };
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
    assert_eq!(dev.adapter_info().backend, "Metal");
    assert!(dev.capabilities().dual_source_blending);
    assert!(dev.capabilities().compute_shaders);
    assert!(!dev.wait_fence(999_999, 0).expect("unsignaled fence"));

    let msl = r#"#include <metal_stdlib>
using namespace metal;
kernel void cs_double(
    device uint* data [[buffer(0)]],
    uint gid [[thread_position_in_grid]]
) {
    if (gid < 4u) {
        data[gid] = data[gid] * 2u + 1u;
    }
}
"#;
    let buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("metal compute test"),
            size: 16,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        })
        .expect("buf");
    let init: [u32; 4] = [1, 2, 3, 4];
    let mut init_bytes = Vec::with_capacity(16);
    for v in init {
        init_bytes.extend_from_slice(&v.to_le_bytes());
    }
    dev.write_buffer(buf, 0, &init_bytes).expect("write");

    let bgl = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("cs_bgl"),
            entries: &[StaticBindSlotEntry {
                binding: 0,
                visibility: ShaderStageFlags::COMPUTE,
                kind: BindingSlotKind::StorageBuffer { min_size: 16 },
            }],
        })
        .expect("bgl");
    let bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("cs_bg"),
            layout: bgl,
            entries: &[BindSlotEntry {
                binding: 0,
                resource: BindSlotResource::Buffer {
                    buffer: buf,
                    offset: 0,
                    size: Some(16),
                },
            }],
        })
        .expect("bg");
    let pipe = dev
        .create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("cs_double"),
            bind_slot_layouts: &[bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("cs_double"),
                source: ShaderSourcePayload::Msl(msl),
                vertex_entry: None,
                fragment_entry: None,
                compute_entry: Some("cs_double"),
                sha256: None,
            },
        })
        .expect("compute pipeline");

    let mut rec = dev.create_command_recorder(Some("cs rec"));
    rec.begin_compute_pass(&ComputePassDescriptor { label: Some("cs") });
    rec.set_compute_pipeline(pipe);
    rec.set_bind_slots(0, bg, &[]);
    rec.dispatch(1, 1, 1);
    rec.end_compute_pass();
    dev.submit(dev.finish_recorder(rec)).expect("submit");

    let out = dev.readback_buffer(buf, 0, 16).expect("readback");
    let vals: Vec<u32> = out
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes)
        .collect();
    assert_eq!(vals, vec![3, 5, 7, 9]);

    dev.destroy_compute_pipeline(pipe);
    dev.destroy_bind_group(bg);
    dev.destroy_bind_slot_layout(bgl);
    dev.destroy_buffer(buf);
    assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
}
