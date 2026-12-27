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
fn transient_heap_tier1_segregation_and_first_use_ops() {
    for role in [
        TransientResourceRole::FilterScratch,
        TransientResourceRole::MaskScratch,
        TransientResourceRole::BackdropScratch,
        TransientResourceRole::IsolationLayer,
    ] {
        assert_eq!(role.heap_class(), TransientHeapClass::RtDsTexturesOnly);
    }
    // 三类 D3D12 Heap Tier 1 互斥堆分类互不相等，保证不会混放于同一 Placed-Heap。
    assert_ne!(
        TransientHeapClass::BuffersOnly,
        TransientHeapClass::NonRtDsTexturesOnly
    );
    assert_ne!(
        TransientHeapClass::BuffersOnly,
        TransientHeapClass::RtDsTexturesOnly
    );
    assert_ne!(
        TransientHeapClass::NonRtDsTexturesOnly,
        TransientHeapClass::RtDsTexturesOnly
    );
    // 穷举验证 `TransientFirstUseOp` 仅允许 `Clear` / `Discard`，在类型层面杜绝别名后首帧 `Load`。
    for op in [TransientFirstUseOp::Clear, TransientFirstUseOp::Discard] {
        match op {
            TransientFirstUseOp::Clear | TransientFirstUseOp::Discard => {}
        }
    }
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
}
