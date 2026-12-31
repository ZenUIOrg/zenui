//! `zenui-gpu` 契约单元测试：双重硬件门禁、双源 LCD 混合态、PQ 三重门禁、DXBC 结构与零售校验和、
//! 外部租约校验与 `CommandRecorder` 契约验证。

use super::*;

fn build_signed_dxbc(parts: &[([u8; 4], &[u8])]) -> Vec<u8> {
    let header_and_table = 32 + parts.len() * 4;
    let mut offsets = Vec::with_capacity(parts.len());
    let mut cursor = header_and_table;
    for (_, payload) in parts {
        offsets.push(cursor as u32);
        cursor += 8 + payload.len();
    }
    let total_size = cursor as u32;
    let mut blob = Vec::with_capacity(cursor);
    blob.extend_from_slice(&DXBC_MAGIC);
    blob.extend_from_slice(&[0u8; 16]);
    blob.extend_from_slice(&1u16.to_le_bytes());
    blob.extend_from_slice(&0u16.to_le_bytes());
    blob.extend_from_slice(&total_size.to_le_bytes());
    blob.extend_from_slice(&(parts.len() as u32).to_le_bytes());
    for off in offsets {
        blob.extend_from_slice(&off.to_le_bytes());
    }
    for (fourcc, payload) in parts {
        blob.extend_from_slice(fourcc);
        blob.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        blob.extend_from_slice(payload);
    }
    let digest = compute_dxbc_checksum(&blob).expect("valid dxbc checksum");
    blob[4..20].copy_from_slice(&digest);
    blob
}

#[test]
fn dx12_hardware_gate_enforces_tier2_and_sm60() {
    assert_eq!(
        evaluate_dx12_hardware_gate(ResourceBindingTier::Tier1, ShaderModel::SM_6_6),
        HardwareGateDecision::RejectedBindingTier(ResourceBindingTier::Tier1)
    );
    assert_eq!(
        evaluate_dx12_hardware_gate(ResourceBindingTier::Tier2, ShaderModel::SM_5_1),
        HardwareGateDecision::RejectedShaderModel(ShaderModel::SM_5_1)
    );
    assert_eq!(
        evaluate_dx12_hardware_gate(ResourceBindingTier::Tier2, ShaderModel::SM_6_0),
        HardwareGateDecision::Accepted
    );
    assert_eq!(
        evaluate_dx12_hardware_gate(ResourceBindingTier::Tier3, ShaderModel::SM_6_6),
        HardwareGateDecision::Accepted
    );
}

#[test]
fn dual_source_lcd_blend_preserves_opaque_dst_alpha() {
    let state = BlendMode::DualSourceLcd
        .to_blend_state()
        .expect("dual source blend state");
    assert_eq!(state.color.src_factor, BlendFactor::One);
    assert_eq!(state.color.dst_factor, BlendFactor::OneMinusSrc1);
    assert_eq!(state.color.operation, BlendOperation::Add);
    assert_eq!(state.alpha.src_factor, BlendFactor::Zero);
    assert_eq!(state.alpha.dst_factor, BlendFactor::One);
    assert_eq!(state.alpha.operation, BlendOperation::Add);
}

#[test]
fn surface_config_pq_bt2020_requires_opaque_hdr_and_present_support() {
    let mut cfg = SurfaceConfig::legacy_srgb8(1920, 1080);
    cfg.format = TextureFormat::Rgb10a2Unorm;
    cfg.color_space = ColorSpace::PqBt2020;

    // SDR 下禁止 PQ
    assert!(!cfg.pq_bt2020_eligible(true));

    // HDR + 不透明 + PRESENT 支持 -> 允许
    cfg.windows_color_mode = WindowsColorMode::Hdr;
    assert!(cfg.pq_bt2020_eligible(true));
    assert!(!cfg.pq_bt2020_eligible(false));

    // 透明表面即使在 HDR 下也严禁 2-bit Alpha PQ
    cfg.alpha_mode = SurfaceAlphaMode::PreMultiplied;
    assert!(!cfg.pq_bt2020_eligible(true));
}

#[test]
fn resolve_for_track_enforces_wcg_sdr_identity_and_transparent_pq_fallback() {
    let win_all = ColorSpaceSupportFlags::LEGACY_SRGB8
        | ColorSpaceSupportFlags::LINEAR_SC_RGB
        | ColorSpaceSupportFlags::PQ_BT2020;

    // 1. 默认 LegacySrgb8 不受显示模式影响。
    let legacy = SurfaceConfig::resolve_for_track(
        WindowColorTrack::LegacySrgb8,
        1920,
        1080,
        SurfaceAlphaMode::Opaque,
        WindowsColorMode::Hdr,
        240.0,
        1.0,
        SubpixelLayout::Rgb,
        3,
        win_all,
    );
    assert_eq!(legacy.format, TextureFormat::Bgra8Unorm);
    assert_eq!(legacy.color_space, ColorSpace::LegacySrgb8);
    assert_eq!(legacy.working_target_format(), TextureFormat::Bgra8Unorm);
    assert_eq!(
        legacy.output_transform_mode(),
        OutputColorTransformMode::Identity
    );
    assert!(legacy.can_direct_copy_present());

    // 2. WCG-SDR 与 SDR 下请求 LinearExtendedFp16（即便 prefer_pq_bt2020=true）均回退 LinearScRgb + Identity，严禁乘 /80。
    for mode in [WindowsColorMode::Sdr, WindowsColorMode::WideColorGamutSdr] {
        let cfg = SurfaceConfig::resolve_for_track(
            WindowColorTrack::LinearExtendedFp16 {
                prefer_pq_bt2020: true,
            },
            1920,
            1080,
            SurfaceAlphaMode::Opaque,
            mode,
            240.0,
            1.0,
            SubpixelLayout::Rgb,
            3,
            win_all,
        );
        assert_eq!(cfg.format, TextureFormat::Rgba16Float);
        assert_eq!(cfg.color_space, ColorSpace::LinearScRgb);
        assert_eq!(cfg.working_target_format(), TextureFormat::Rgba16Float);
        assert_eq!(
            cfg.output_transform_mode(),
            OutputColorTransformMode::Identity
        );
        assert!(cfg.can_direct_copy_present());
    }

    // 3. 透明表面在 HDR 下请求 PQ BT.2020 必须自动回退 LinearScRgb（Rgba16Float），绝不生成 2-bit Alpha Rgb10a2Unorm。
    let transparent_pq = SurfaceConfig::resolve_for_track(
        WindowColorTrack::LinearExtendedFp16 {
            prefer_pq_bt2020: true,
        },
        1920,
        1080,
        SurfaceAlphaMode::PreMultiplied,
        WindowsColorMode::Hdr,
        240.0,
        1.0,
        SubpixelLayout::Unknown,
        3,
        win_all,
    );
    assert_eq!(transparent_pq.format, TextureFormat::Rgba16Float);
    assert_eq!(transparent_pq.color_space, ColorSpace::LinearScRgb);
    assert_eq!(
        transparent_pq.output_transform_mode(),
        OutputColorTransformMode::WindowsHdrScRgb
    );
    assert!(!transparent_pq.can_direct_copy_present());

    // 4. 不透明 + HDR + PRESENT 支持 -> 选用 Rgb10a2Unorm + PqBt2020；缺少 PRESENT 时自动回退 LinearScRgb。
    let opaque_pq = SurfaceConfig::resolve_for_track(
        WindowColorTrack::LinearExtendedFp16 {
            prefer_pq_bt2020: true,
        },
        1920,
        1080,
        SurfaceAlphaMode::Opaque,
        WindowsColorMode::Hdr,
        240.0,
        1.0,
        SubpixelLayout::Rgb,
        3,
        win_all,
    );
    assert_eq!(opaque_pq.format, TextureFormat::Rgb10a2Unorm);
    assert_eq!(opaque_pq.color_space, ColorSpace::PqBt2020);
    assert_eq!(
        opaque_pq.working_target_format(),
        TextureFormat::Rgba16Float
    );
    assert_eq!(
        opaque_pq.output_transform_mode(),
        OutputColorTransformMode::WindowsPqBt2020
    );
    assert!(!opaque_pq.can_direct_copy_present());

    let no_pq_present = SurfaceConfig::resolve_for_track(
        WindowColorTrack::LinearExtendedFp16 {
            prefer_pq_bt2020: true,
        },
        1920,
        1080,
        SurfaceAlphaMode::Opaque,
        WindowsColorMode::Hdr,
        240.0,
        1.0,
        SubpixelLayout::Rgb,
        3,
        ColorSpaceSupportFlags::LEGACY_SRGB8 | ColorSpaceSupportFlags::LINEAR_SC_RGB,
    );
    assert_eq!(no_pq_present.format, TextureFormat::Rgba16Float);
    assert_eq!(no_pq_present.color_space, ColorSpace::LinearScRgb);

    // 5. macOS LinearEdr 支持时选用 Rgba16Float + LinearEdr + MacOsLinearEdr。
    let mac_edr = SurfaceConfig::resolve_for_track(
        WindowColorTrack::LinearExtendedFp16 {
            prefer_pq_bt2020: false,
        },
        2560,
        1440,
        SurfaceAlphaMode::Opaque,
        WindowsColorMode::Sdr,
        80.0,
        2.5,
        SubpixelLayout::Unknown,
        3,
        ColorSpaceSupportFlags::LEGACY_SRGB8 | ColorSpaceSupportFlags::LINEAR_EDR,
    );
    assert_eq!(mac_edr.format, TextureFormat::Rgba16Float);
    assert_eq!(mac_edr.color_space, ColorSpace::LinearEdr);
    assert_eq!(
        mac_edr.output_transform_mode(),
        OutputColorTransformMode::MacOsLinearEdr
    );
}

#[test]
fn dxbc_validation_checks_structure_checksum_and_rejects_bypass_sentinels() {
    // 覆盖 rem < 56 与 rem >= 56 两条 DXBC 零售校验和填充分支，并用独立预计算的标准摘要固定回归基线。
    let short_blob = build_signed_dxbc(&[(*b"DXIL", &[1, 2, 3, 4])]);
    assert!((short_blob.len() - 20) % 64 < 56);
    let info = validate_dxbc_container(&short_blob).expect("valid short dxbc");
    assert_eq!(info.part_count, 1);
    assert_eq!(
        info.digest,
        [
            0xc1, 0xd3, 0x40, 0x8d, 0x0e, 0x0a, 0x4c, 0x69, 0xb4, 0x89, 0x32, 0x72, 0xc8, 0xe5,
            0x36, 0x1e,
        ]
    );

    let long_payload = vec![0xABu8; 36];
    let long_blob = build_signed_dxbc(&[(*b"DXIL", &long_payload)]);
    assert!((long_blob.len() - 20) % 64 >= 56);
    let long_info = validate_dxbc_container(&long_blob).expect("valid long dxbc");
    assert_eq!(
        long_info.digest,
        [
            0xd8, 0x25, 0xf8, 0xb2, 0xa5, 0x23, 0xf6, 0x27, 0x7c, 0x6e, 0x09, 0xac, 0xdd, 0xcb,
            0xdf, 0x24,
        ]
    );

    // 篡改单字节负载必须触发校验和失配。
    let mut tampered = short_blob.clone();
    *tampered.last_mut().unwrap() ^= 0xFF;
    assert!(matches!(
        validate_dxbc_container(&tampered),
        Err(DxbcValidationError::ChecksumMismatch { .. })
    ));

    // 明令拒收 BYPASS 与 PREVIEW_BYPASS 哨兵及全零摘要。
    for sentinel in [DXBC_BYPASS_DIGEST, DXBC_PREVIEW_BYPASS_DIGEST] {
        let mut bypassed = short_blob.clone();
        bypassed[4..20].copy_from_slice(&sentinel);
        assert_eq!(
            validate_dxbc_container(&bypassed),
            Err(DxbcValidationError::BypassSentinelRejected)
        );
    }
    let mut zeroed = short_blob.clone();
    zeroed[4..20].fill(0);
    assert_eq!(
        validate_dxbc_container(&zeroed),
        Err(DxbcValidationError::UnsignedZeroDigest)
    );

    // 缺少 DXIL 块必须报错。
    let no_dxil = build_signed_dxbc(&[(*b"STAT", &[0u8; 8])]);
    assert_eq!(
        validate_dxbc_container(&no_dxil),
        Err(DxbcValidationError::MissingDxilPart)
    );

    // 不支持的容器主/次版本必须报错。
    let mut bad_ver = short_blob.clone();
    bad_ver[20..22].copy_from_slice(&2u16.to_le_bytes());
    let d = compute_dxbc_checksum(&bad_ver).expect("checksum");
    bad_ver[4..20].copy_from_slice(&d);
    assert_eq!(
        validate_dxbc_container(&bad_ver),
        Err(DxbcValidationError::UnsupportedVersion { major: 2, minor: 0 })
    );
}

#[test]
fn transient_heap_tier1_segregation_and_command_recorder_contracts() {
    use std::ops::Range;

    for role in [
        TransientResourceRole::FilterScratch,
        TransientResourceRole::MaskScratch,
        TransientResourceRole::BackdropScratch,
        TransientResourceRole::IsolationLayer,
    ] {
        assert_eq!(role.heap_class(), TransientHeapClass::RtDsTexturesOnly);
    }

    // 校验 `from_premul_rgba8` 不二次预乘，而 `from_straight_rgba8` 对非预乘输入执行预乘。
    let straight = ClearColor::from_straight_rgba8([128, 64, 0, 128]);
    let premul = ClearColor::from_premul_rgba8([128, 64, 0, 128]);
    let half = 128.0 / 255.0;
    assert!((premul.r - half).abs() < 1e-12);
    assert!((premul.g - (64.0 / 255.0)).abs() < 1e-12);
    assert!((premul.a - half).abs() < 1e-12);
    assert!((straight.r - half * half).abs() < 1e-12);
    assert!((straight.g - (64.0 / 255.0) * half).abs() < 1e-12);
    assert!((straight.a - half).abs() < 1e-12);

    // 校验 `CommandRecorder::draw_instanced` 默认转发与 `aliasing_barrier` 携带互斥堆类别及首次清零语义。
    #[derive(Default)]
    struct MockRecorder {
        draws: Vec<(Range<u32>, Range<u32>)>,
        barriers: Vec<AliasingBarrier>,
    }

    impl CommandRecorder for MockRecorder {
        fn begin_render_pass(&mut self, _desc: &RenderPassDescriptor<'_>) {}
        fn end_render_pass(&mut self) {}
        fn begin_compute_pass(&mut self, _desc: &ComputePassDescriptor<'_>) {}
        fn end_compute_pass(&mut self) {}
        fn set_pipeline(&mut self, _pipeline: RenderPipelineId) {}
        fn set_compute_pipeline(&mut self, _pipeline: ComputePipelineId) {}
        fn set_bind_slots(&mut self, _group: u32, _bind_group: BindGroupId, _offsets: &[u32]) {}
        fn set_vertex_buffer(&mut self, _: u32, _: BufferId, _: u64, _: Option<u64>) {}
        fn set_index_buffer(&mut self, _: BufferId, _: IndexFormat, _: u64, _: Option<u64>) {}
        fn set_root_constants(&mut self, _offset: u32, _data: &[u8]) {}
        fn set_scissor_rect(&mut self, _rect: RectU32) {}
        fn set_viewport(&mut self, _viewport: ViewportRect) {}
        fn draw(&mut self, vertices: Range<u32>, instances: Range<u32>) {
            self.draws.push((vertices, instances));
        }
        fn draw_indexed(&mut self, _: Range<u32>, _: i32, _: Range<u32>) {}
        fn dispatch(&mut self, _: u32, _: u32, _: u32) {}
        fn copy_buffer_to_buffer(&mut self, _: BufferId, _: u64, _: BufferId, _: u64, _: u64) {}
        fn copy_texture_region(&mut self, _: TextureCopyOrigin, _: TextureCopyOrigin, _: Extent3d) {
        }
        fn copy_texture_to_buffer(
            &mut self,
            _: TextureCopyOrigin,
            _: BufferId,
            _: TextureDataLayout,
            _: Extent3d,
        ) {
        }
        fn clear_resource(&mut self, _: TextureViewId, _: ClearColor) {}
        fn resource_barrier(&mut self, _: &[ResourceBarrier]) {}
        fn aliasing_barrier(&mut self, barriers: &[AliasingBarrier]) {
            self.barriers.extend_from_slice(barriers);
        }
    }

    let mut rec = MockRecorder::default();
    rec.draw_instanced(0..6, 4, 2);
    assert_eq!(rec.draws, vec![(0..6, 2..6)]);
    let after_tex = TextureId::from_raw(1).expect("tex id");
    let barrier = AliasingBarrier {
        before: None,
        after: after_tex,
        heap_class: TransientResourceRole::FilterScratch.heap_class(),
        first_use: TransientFirstUseOp::Clear,
    };
    rec.aliasing_barrier(&[barrier]);
    assert_eq!(rec.barriers, vec![barrier]);

    // `ReadbackPixels::pixel_4` 在 `start = usize::MAX - 3` 边界处用 `checked_add(4)` 防溢出，不触发 debug panic。
    let rb_overflow = ReadbackPixels {
        bytes: Vec::new(),
        bytes_per_row: u32::MAX - 1,
        width: u32::MAX,
        height: u32::MAX,
        format: TextureFormat::Rgba8Unorm,
    };
    assert_eq!(rb_overflow.pixel_4(u32::MAX - 1, u32::MAX - 1), None);
    let rb_valid = ReadbackPixels {
        bytes: vec![1, 2, 3, 4, 5, 6, 7, 8],
        bytes_per_row: 8,
        width: 2,
        height: 1,
        format: TextureFormat::Rgba8Unorm,
    };
    assert_eq!(rb_valid.pixel_4(1, 0), Some([5, 6, 7, 8]));
}

#[test]
fn pso_cache_policy_bypasses_fallback_adapters() {
    let policy = PsoCachePolicy::default();
    let warp = GpuAdapterInfo {
        name: String::from("Microsoft Basic Render Driver"),
        backend: String::from("Dx12"),
        device_type: String::from("Cpu"),
        driver: String::new(),
        driver_info: String::new(),
        fallback: true,
    };
    let hw = GpuAdapterInfo {
        fallback: false,
        ..warp.clone()
    };
    assert!(!policy.should_use_disk_cache(&warp));
    assert!(policy.should_use_disk_cache(&hw));
}

#[test]
fn surface_lease_enforces_epoch_adapter_and_crop_invariants() {
    let e1 = DeviceEpoch::new(1).expect("epoch 1");
    let e2 = DeviceEpoch::new(2).expect("epoch 2");
    let handle = ExternalTextureHandle::new(7, 1, e1).expect("handle");
    let desc = ExternalTextureDesc {
        width: 128,
        height: 64,
        format: TextureFormat::Rgba8Unorm,
        color_space: ColorSpace::LegacySrgb8,
        alpha_mode: ExternalAlphaMode::Premultiplied,
        source_crop: Some(RectU32::new(4, 4, 32, 32)),
        orientation: ExternalOrientation::TopLeft,
        sync: ExternalSyncKind::SameQueue,
    };
    let mut lease = SurfaceLease::new(handle, 1, 10, Some(0x1234), desc);
    assert!(!lease.is_transient_aliasable());
    lease.validate_for_consume(e1, Some(0x1234)).expect("valid");
    assert!(lease.validate_for_consume(e2, Some(0x1234)).is_err());
    assert!(lease.validate_for_consume(e1, Some(0x5678)).is_err());
    let missing_luid_lease = SurfaceLease::new(handle, 1, 10, None, desc);
    assert!(
        missing_luid_lease
            .validate_for_consume(e1, Some(0x1234))
            .is_err(),
        "missing adapter_luid must be rejected when device reports a LUID"
    );
    lease.invalidate();
    assert!(lease.validate_for_consume(e1, Some(0x1234)).is_err());

    // 校验 `source_crop` 的 `u32` 加法溢出不会因饱和截断绕过边界检查。
    let overflow_desc = ExternalTextureDesc {
        width: u32::MAX,
        height: 64,
        source_crop: Some(RectU32::new(u32::MAX - 4, 0, 16, 16)),
        ..desc
    };
    let overflow_lease = SurfaceLease::new(handle, 1, 11, Some(0x1234), overflow_desc);
    assert!(
        overflow_lease
            .validate_for_consume(e1, Some(0x1234))
            .is_err()
    );
}

#[test]
fn aot_binding_manifest_rejects_sampler_oob_and_msl_sizes_slot_collision() {
    assert!(
        SamplerHeapSlot::new(NAGA_SAMPLER_HEAP_CAPACITY, SamplerDescriptor::default()).is_err()
    );
    assert!(
        SamplerHeapSlot::new(NAGA_SAMPLER_HEAP_CAPACITY - 1, SamplerDescriptor::default()).is_ok()
    );

    let bad_msl = AotBindingManifest {
        msl_entries: vec![MslAotEntryPointMap {
            entry_point: String::from("fs_main"),
            resources: vec![MslBindingTarget {
                group: 0,
                binding: 0,
                buffer_slot: Some(RESERVED_MSL_SIZES_BUFFER_SLOT as u8),
                texture_slot: None,
                sampler_slot: None,
            }],
            sizes_buffer_slot: Some(RESERVED_MSL_SIZES_BUFFER_SLOT as u8),
            dummy_sizes_buffer_min_bytes: 64,
            immediates_buffer_slot: None,
        }],
        ..Default::default()
    };
    assert!(bad_msl.validate().is_err());

    let bad_vertex_overlap = AotBindingManifest {
        msl_entries: vec![MslAotEntryPointMap {
            entry_point: String::from("vs_main"),
            resources: vec![MslBindingTarget {
                group: 0,
                binding: 0,
                buffer_slot: Some(RESERVED_MSL_VERTEX_BUFFER_BASE as u8),
                texture_slot: None,
                sampler_slot: None,
            }],
            sizes_buffer_slot: None,
            dummy_sizes_buffer_min_bytes: 0,
            immediates_buffer_slot: None,
        }],
        ..Default::default()
    };
    assert!(bad_vertex_overlap.validate().is_err());
}

#[test]
fn sha256_matches_nist_fips_180_4_vectors_and_hex_roundtrip() {
    let cases: &[(&[u8], &str)] = &[
        (
            b"",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            b"abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        // 56 字节输入覆盖 `tail.len() >= 56` 双尾块填充分支。
        (
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        // 64 字节输入覆盖整块边界 + 空尾块分支。
        (
            &[b'a'; 64],
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb",
        ),
    ];
    for &(input, expected_hex) in cases {
        let digest = compute_sha256(input);
        assert_eq!(format_sha256_hex(&digest), expected_hex);
        assert_eq!(parse_sha256_hex(expected_hex), Some(digest));
    }
    assert_eq!(parse_sha256_hex("deadbeef"), None);
    assert_eq!(parse_sha256_hex(&"z".repeat(64)), None);
}
