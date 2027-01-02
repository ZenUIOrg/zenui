//! 真实 D3D12 运行期 PSO 加载验证（Stage 3C-1 硬退出门禁）。
//!
//! 直接通过 Win32 D3D12（WARP / 硬件 `ID3D12Device`）为全部 29 份离线 AOT 生产着色器的
//! 33 组管线（32 组图形管线 + 1 组 `canvas_cull` 计算管线，含 `mip_downsample` 图像 2×2 Mip 降采样、`early_z_prepass` 纯顶点深度预通、`sdf_quad_affine` 仿射圆角/超椭圆、
//! `isolation_blend` 双片元入口、`output_pass` 双轨 HDR/PQ 输出、`optical_material` 四片元入口、
//! `sdf_lcd_text` 双源混合、`slug_text` 二次贝塞尔、`sparse_strips_*` `ByteAddressBuffer` RAW SRV
//! 与 `nagaSamplerHeap[2048]` + `space8` 采样器索引缓冲）构造真实根签名与 `ID3D12PipelineState`，
//! 并验证 `CreateGraphicsPipelineState` 全部返回 `S_OK`；同时验证篡改/BYPASS DXIL 被 D3D12 与
//! `validate_dxbc_container` 严格拒收。

use std::ptr;

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1_0, D3D_SHADER_MODEL_6_0, D3D12_APPEND_ALIGNED_ELEMENT,
    D3D12_BLEND_DESC, D3D12_BLEND_INV_SRC_ALPHA, D3D12_BLEND_INV_SRC1_COLOR, D3D12_BLEND_ONE,
    D3D12_BLEND_OP_ADD, D3D12_BLEND_ZERO, D3D12_COLOR_WRITE_ENABLE_ALL,
    D3D12_COLOR_WRITE_ENABLE_RED, D3D12_COMPARISON_FUNC_LESS, D3D12_COMPUTE_PIPELINE_STATE_DESC,
    D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF, D3D12_CULL_MODE_NONE, D3D12_DEPTH_STENCIL_DESC,
    D3D12_DEPTH_WRITE_MASK_ALL, D3D12_DESCRIPTOR_RANGE, D3D12_DESCRIPTOR_RANGE_TYPE_CBV,
    D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
    D3D12_DESCRIPTOR_RANGE_TYPE_UAV, D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS,
    D3D12_FEATURE_DATA_SHADER_MODEL, D3D12_FEATURE_SHADER_MODEL, D3D12_FILL_MODE_SOLID,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
    D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC, D3D12_PIPELINE_STATE_FLAG_NONE,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_RASTERIZER_DESC, D3D12_RENDER_TARGET_BLEND_DESC,
    D3D12_RESOURCE_BINDING_TIER_2, D3D12_ROOT_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER,
    D3D12_ROOT_PARAMETER_0, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_SIGNATURE_DESC,
    D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT, D3D12_ROOT_SIGNATURE_FLAG_NONE,
    D3D12_SHADER_BYTECODE, D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_PIXEL,
    D3D12CreateDevice, D3D12SerializeRootSignature, ID3D12Device, ID3D12PipelineState,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_D16_UNORM, DXGI_FORMAT_R8_UNORM,
    DXGI_FORMAT_R32G32_UINT, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32B32A32_UINT,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
use windows::core::s;
use zenui_gpu::{
    DXBC_BYPASS_DIGEST, DxbcValidationError, NAGA_SAMPLER_HEAP_CAPACITY, validate_dxbc_container,
};
use zenui_render::gpu::aot_shaders::{self, AotShaderEntry};

fn create_d3d12_warp_device() -> ID3D12Device {
    // SAFETY: 标准无状态 DXGI 工厂与 WARP 软件适配器枚举，满足 D3D12 Tier-3 与 SM 6.x。
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().expect("CreateDXGIFactory1");
        let warp: IDXGIAdapter = factory.EnumWarpAdapter().expect("EnumWarpAdapter");
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device)
            .expect("D3D12CreateDevice on WARP");
        let device = device.expect("ID3D12Device");

        // 确认 WARP 满足 ADR-0095 双重硬件门禁：ResourceBindingTier >= TIER_2 且 SM >= 6.0。
        let mut opts = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
        device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS,
                (&raw mut opts).cast(),
                std::mem::size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
            )
            .expect("CheckFeatureSupport OPTIONS");
        assert!(
            opts.ResourceBindingTier.0 >= D3D12_RESOURCE_BINDING_TIER_2.0,
            "WARP must satisfy ResourceBindingTier >= TIER_2"
        );
        let mut sm = D3D12_FEATURE_DATA_SHADER_MODEL {
            HighestShaderModel: D3D_SHADER_MODEL_6_0,
        };
        device
            .CheckFeatureSupport(
                D3D12_FEATURE_SHADER_MODEL,
                (&raw mut sm).cast(),
                std::mem::size_of::<D3D12_FEATURE_DATA_SHADER_MODEL>() as u32,
            )
            .expect("CheckFeatureSupport SHADER_MODEL");
        assert!(
            sm.HighestShaderModel.0 >= D3D_SHADER_MODEL_6_0.0,
            "WARP must satisfy ShaderModel >= 6.0"
        );
        device
    }
}

/// 构造覆盖 ZenUI 全部 29 份离线 AOT 着色器寄存器空间（`space0..2` CBV/SRV、`space8` 采样器索引缓冲 SRV、
/// 与 `s0..=s2047, space0` `nagaSamplerHeap[2048]`）的通用测试根签名（故意不含 `space1` 比较采样器堆，
/// 若任何 DXIL 泄漏 `nagaComparisonSamplerHeap` 将被 D3D12 直接拒收）。
fn create_zenui_abi_root_signature(device: &ID3D12Device) -> ID3D12RootSignature {
    let cbv_srv_ranges = [
        // space0: b0 (UBO) + t0..=t3 (textures / storage)
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_CBV,
            NumDescriptors: 2,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: 0,
        },
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 4,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: 2,
        },
        // space1: t0..=t4 (atlas / lut / sparse-strips ByteAddressBuffer RAW SRVs / filter textures)
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 6,
            BaseShaderRegister: 0,
            RegisterSpace: 1,
            OffsetInDescriptorsFromTableStart: 6,
        },
        // space2: t0..=t1 (sparse_strips_image texture)
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 2,
            BaseShaderRegister: 0,
            RegisterSpace: 2,
            OffsetInDescriptorsFromTableStart: 12,
        },
        // space8: t0..=t3 (StructuredBuffer<uint> nagaGroup{G}SamplerIndexArray)
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 4,
            BaseShaderRegister: 0,
            RegisterSpace: 8,
            OffsetInDescriptorsFromTableStart: 14,
        },
    ];
    let sampler_range = [D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER,
        NumDescriptors: NAGA_SAMPLER_HEAP_CAPACITY,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    }];

    let params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: cbv_srv_ranges.len() as u32,
                    pDescriptorRanges: cbv_srv_ranges.as_ptr(),
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: sampler_range.len() as u32,
                    pDescriptorRanges: sampler_range.as_ptr(),
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
    ];

    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: 0,
        pStaticSamplers: ptr::null(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
    };

    // SAFETY: 所有指针指向当前栈帧存活的切片；序列化 blob 由 COM 指针托管释放。
    unsafe {
        let mut blob = None;
        let mut err_blob = None;
        let hr = D3D12SerializeRootSignature(
            &desc,
            D3D_ROOT_SIGNATURE_VERSION_1_0,
            &mut blob,
            Some(&mut err_blob),
        );
        if let Err(err) = hr {
            let msg = err_blob
                .map(|b| {
                    let ptr = b.GetBufferPointer().cast::<u8>();
                    let len = b.GetBufferSize();
                    if ptr.is_null() || len == 0 {
                        String::new()
                    } else {
                        String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
                    }
                })
                .unwrap_or_default();
            panic!("D3D12SerializeRootSignature failed: {err}: {msg}");
        }
        let blob = blob.expect("serialized root sig blob");
        let ptr = blob.GetBufferPointer().cast::<u8>();
        let len = blob.GetBufferSize();
        assert!(
            !ptr.is_null() && len > 0,
            "D3D12SerializeRootSignature returned empty root signature blob"
        );
        let bytes = std::slice::from_raw_parts(ptr, len);
        device
            .CreateRootSignature(0, bytes)
            .expect("CreateRootSignature")
    }
}

enum InputLayoutKind {
    None,
    Float4x(u32),
    Float4AndUint4(u32),
    GpuStrip,
}

fn input_elements(kind: InputLayoutKind) -> Vec<D3D12_INPUT_ELEMENT_DESC> {
    match kind {
        InputLayoutKind::None => Vec::new(),
        InputLayoutKind::Float4x(count) => (0..count)
            .map(|loc| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: s!("LOC"),
                SemanticIndex: loc,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlot: 0,
                AlignedByteOffset: loc * 16,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            })
            .collect(),
        InputLayoutKind::Float4AndUint4(f4_count) => {
            let mut out: Vec<D3D12_INPUT_ELEMENT_DESC> = (0..f4_count)
                .map(|loc| D3D12_INPUT_ELEMENT_DESC {
                    SemanticName: s!("LOC"),
                    SemanticIndex: loc,
                    Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                    InputSlot: 0,
                    AlignedByteOffset: loc * 16,
                    InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                    InstanceDataStepRate: 1,
                })
                .collect();
            out.push(D3D12_INPUT_ELEMENT_DESC {
                SemanticName: s!("LOC"),
                SemanticIndex: f4_count,
                Format: DXGI_FORMAT_R32G32B32A32_UINT,
                InputSlot: 0,
                AlignedByteOffset: f4_count * 16,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            });
            out
        }
        InputLayoutKind::GpuStrip => vec![
            D3D12_INPUT_ELEMENT_DESC {
                SemanticName: s!("LOC"),
                SemanticIndex: 0,
                Format: DXGI_FORMAT_R32G32B32A32_UINT,
                InputSlot: 0,
                AlignedByteOffset: 0,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            },
            D3D12_INPUT_ELEMENT_DESC {
                SemanticName: s!("LOC"),
                SemanticIndex: 1,
                Format: DXGI_FORMAT_R32G32_UINT,
                InputSlot: 0,
                AlignedByteOffset: D3D12_APPEND_ALIGNED_ELEMENT,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                InstanceDataStepRate: 1,
            },
        ],
    }
}

fn shader_pipeline_spec(
    name: &str,
) -> (InputLayoutKind, DXGI_FORMAT, D3D12_RENDER_TARGET_BLEND_DESC) {
    let replace_all = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: false.into(),
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        ..Default::default()
    };
    let replace_red = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: false.into(),
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_RED.0 as u8,
        ..Default::default()
    };
    let premul_over = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: D3D12_BLEND_ONE,
        DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        ..Default::default()
    };
    let dual_source_lcd = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: D3D12_BLEND_ONE,
        DestBlend: D3D12_BLEND_INV_SRC1_COLOR,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ZERO,
        DestBlendAlpha: D3D12_BLEND_ONE,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        ..Default::default()
    };

    match name {
        "sdf_quad_affine" => (
            InputLayoutKind::Float4AndUint4(9),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            premul_over,
        ),
        "sdf_quad" | "sdf_quad_dashed" | "sdf_image" => (
            InputLayoutKind::Float4AndUint4(8),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            premul_over,
        ),
        "sdf_shadow_ring"
        | "sdf_shadow_blur_lut"
        | "sdf_shadow_blur_gl10"
        | "sdf_shadow_sharp_offset" => (
            InputLayoutKind::Float4AndUint4(7),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            premul_over,
        ),
        "sdf_sprite" => (
            InputLayoutKind::Float4AndUint4(5),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            premul_over,
        ),
        "sdf_lcd_text" => (
            InputLayoutKind::Float4AndUint4(5),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            dual_source_lcd,
        ),
        "slug_text" => (
            InputLayoutKind::Float4AndUint4(6),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            premul_over,
        ),
        "sdf_layer" => (
            InputLayoutKind::Float4x(4),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            premul_over,
        ),
        "early_z_prepass" => (
            InputLayoutKind::Float4x(2),
            DXGI_FORMAT_D16_UNORM,
            replace_all,
        ),
        "clip_mask" => (InputLayoutKind::GpuStrip, DXGI_FORMAT_R8_UNORM, replace_red),
        "sparse_strips_main" | "sparse_strips_image" => (
            InputLayoutKind::GpuStrip,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            premul_over,
        ),
        "mask_composite" => (InputLayoutKind::None, DXGI_FORMAT_R8_UNORM, replace_red),
        "sdf_clear" | "isolation_blend" | "filter_color" | "filter_blur" | "filter_scale"
        | "filter_drop_shadow" | "mask_apply" | "mask_affine_sample" | "mip_downsample"
        | "output_pass" | "optical_material" => (
            InputLayoutKind::None,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            replace_all,
        ),
        other => panic!("unmapped AOT shader `{other}` in D3D12 PSO verification matrix"),
    }
}

fn create_pso(
    device: &ID3D12Device,
    root_sig: &ID3D12RootSignature,
    vs_dxil: &[u8],
    ps_dxil: &[u8],
    elements: &[D3D12_INPUT_ELEMENT_DESC],
    rtv_format: DXGI_FORMAT,
    rt_blend: D3D12_RENDER_TARGET_BLEND_DESC,
) -> windows::core::Result<ID3D12PipelineState> {
    let mut blend = D3D12_BLEND_DESC::default();
    blend.RenderTarget[0] = rt_blend;

    let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root_sig.clone())),
        VS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: vs_dxil.as_ptr().cast(),
            BytecodeLength: vs_dxil.len(),
        },
        PS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: ps_dxil.as_ptr().cast(),
            BytecodeLength: ps_dxil.len(),
        },
        BlendState: blend,
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF,
            ..Default::default()
        },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC::default(),
        InputLayout: D3D12_INPUT_LAYOUT_DESC {
            pInputElementDescs: if elements.is_empty() {
                ptr::null()
            } else {
                elements.as_ptr()
            },
            NumElements: elements.len() as u32,
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_PIPELINE_STATE_FLAG_NONE,
        ..Default::default()
    };
    desc.RTVFormats[0] = rtv_format;

    // SAFETY: `desc` 内全部字节码与输入布局指针在调用期间有效，`pRootSignature` 持有有效引用计数。
    let result = unsafe { device.CreateGraphicsPipelineState(&desc) };
    drop(std::mem::ManuallyDrop::into_inner(desc.pRootSignature));
    result
}

fn create_zenui_compute_root_signature(device: &ID3D12Device) -> ID3D12RootSignature {
    let ranges = [
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_CBV,
            NumDescriptors: 2,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: 0,
        },
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 4,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: 2,
        },
        D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
            NumDescriptors: 4,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: 6,
        },
    ];
    let params = [D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                NumDescriptorRanges: ranges.len() as u32,
                pDescriptorRanges: ranges.as_ptr(),
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: 0,
        pStaticSamplers: ptr::null(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    // SAFETY: 所有指针指向当前栈帧存活切片；序列化 blob 由 COM 指针托管释放。
    unsafe {
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1_0, &mut blob, None)
            .expect("D3D12SerializeRootSignature(compute)");
        let blob = blob.expect("compute root sig blob");
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        device
            .CreateRootSignature(0, bytes)
            .expect("CreateRootSignature(compute)")
    }
}

fn verify_shader_psos(
    device: &ID3D12Device,
    root_sig: &ID3D12RootSignature,
    compute_root_sig: &ID3D12RootSignature,
    shader: &AotShaderEntry,
) -> usize {
    if let Some(cs) = shader.dxil_entries.iter().find(|e| e.stage == "compute") {
        let cs_bytes = cs
            .dxil
            .unwrap_or_else(|| panic!("{}: missing embedded Windows CS DXIL", shader.name));
        validate_dxbc_container(cs_bytes)
            .unwrap_or_else(|e| panic!("{}: CS DXBC invalid: {e}", shader.name));
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(compute_root_sig.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: cs_bytes.as_ptr().cast(),
                BytecodeLength: cs_bytes.len(),
            },
            NodeMask: 0,
            Flags: D3D12_PIPELINE_STATE_FLAG_NONE,
            ..Default::default()
        };
        // SAFETY: `desc` 内计算字节码与根签名 COM 引用有效。
        let res: windows::core::Result<ID3D12PipelineState> =
            unsafe { device.CreateComputePipelineState(&desc) };
        drop(std::mem::ManuallyDrop::into_inner(desc.pRootSignature));
        let pso = res.unwrap_or_else(|err| {
            panic!(
                "D3D12 CreateComputePipelineState failed for `{}` ({}): {err}",
                shader.name, cs.wgsl_entry
            )
        });
        drop(pso);
        return 1;
    }

    let vs = shader
        .dxil_entries
        .iter()
        .find(|e| e.stage == "vertex")
        .unwrap_or_else(|| panic!("{}: missing vertex DXIL entry", shader.name));
    let vs_bytes = vs
        .dxil
        .unwrap_or_else(|| panic!("{}: missing embedded Windows VS DXIL", shader.name));
    validate_dxbc_container(vs_bytes)
        .unwrap_or_else(|e| panic!("{}: VS DXBC invalid: {e}", shader.name));

    let (layout_kind, rtv_format, blend) = shader_pipeline_spec(shader.name);
    let elements = input_elements(layout_kind);
    let mut created = 0usize;

    if shader.name == "early_z_prepass" {
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root_sig.clone())),
            VS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: vs_bytes.as_ptr().cast(),
                BytecodeLength: vs_bytes.len(),
            },
            PS: D3D12_SHADER_BYTECODE::default(),
            BlendState: D3D12_BLEND_DESC::default(),
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF,
                ..Default::default()
            },
            DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_LESS,
                ..Default::default()
            },
            InputLayout: D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: elements.as_ptr(),
                NumElements: elements.len() as u32,
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 0,
            DSVFormat: DXGI_FORMAT_D16_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_PIPELINE_STATE_FLAG_NONE,
            ..Default::default()
        };
        // SAFETY: `desc` 内全部字节码与输入布局指针在调用期间有效，`pRootSignature` 持有有效引用计数。
        let res: windows::core::Result<ID3D12PipelineState> =
            unsafe { device.CreateGraphicsPipelineState(&desc) };
        drop(std::mem::ManuallyDrop::into_inner(desc.pRootSignature));
        let pso = res.unwrap_or_else(|err| {
            panic!(
                "D3D12 CreateGraphicsPipelineState failed for depth-only `early_z_prepass`: {err}"
            )
        });
        drop(pso);
        return 1;
    }

    for fs in shader.dxil_entries.iter().filter(|e| e.stage == "fragment") {
        let ps_bytes = fs
            .dxil
            .unwrap_or_else(|| panic!("{}: missing embedded Windows FS DXIL", shader.name));
        validate_dxbc_container(ps_bytes)
            .unwrap_or_else(|e| panic!("{}/{}: PS DXBC invalid: {e}", shader.name, fs.wgsl_entry));

        let pso = create_pso(
            device, root_sig, vs_bytes, ps_bytes, &elements, rtv_format, blend,
        )
        .unwrap_or_else(|err| {
            panic!(
                "D3D12 CreateGraphicsPipelineState failed for `{}` ({} + {}): {err}",
                shader.name, vs.wgsl_entry, fs.wgsl_entry
            )
        });
        drop(pso);
        created += 1;
    }
    created
}

#[test]
fn d3d12_loads_all_aot_shaders_and_rejects_bypass_signature() {
    let device = create_d3d12_warp_device();
    let root_sig = create_zenui_abi_root_signature(&device);
    let compute_root_sig = create_zenui_compute_root_signature(&device);

    let has_shader = |name: &str| aot_shaders::ALL_SHADERS.iter().any(|s| s.name == name);
    let has_dashed = has_shader("sdf_quad_dashed");
    let has_shadows = has_shader("sdf_shadow_ring");
    let has_effects = has_shader("filter_color");
    let has_optical = has_shader("optical_material");
    let has_slug = has_shader("slug_text");
    let has_canvas = has_shader("canvas_cull");
    // 校验 `zenui-windows` 自身开启的每个特性都确实转发到了 `zenui-render` 的 AOT 表，
    // 同时允许 `--workspace` 特征统一时由同仓成员（如 `zenui-gallery`）额外启用超集特性。
    assert!(!cfg!(feature = "dashed-borders") || has_dashed);
    assert!(!cfg!(feature = "shadows") || has_shadows);
    assert!(!cfg!(feature = "effects") || has_effects);
    assert!(!cfg!(feature = "optical-material") || has_optical);
    assert!(!cfg!(feature = "slug-text") || has_slug);
    assert!(!cfg!(feature = "infinite-canvas") || has_canvas);

    let expected_shaders = 14
        + usize::from(has_dashed)
        + usize::from(has_shadows) * 3
        + usize::from(aot_shaders::HAS_SHADOW_BLUR_GL10)
        + usize::from(has_effects || has_shadows) * 2
        + usize::from(has_effects) * 5
        + usize::from(has_optical)
        + usize::from(has_slug)
        + usize::from(has_canvas);
    assert_eq!(
        aot_shaders::ALL_SHADERS.len(),
        expected_shaders,
        "unexpected embedded AOT shader count (has_optical={has_optical}, has_canvas={has_canvas}, has_gl10={})",
        aot_shaders::HAS_SHADOW_BLUR_GL10
    );

    let mut total_psos = 0usize;
    for shader in aot_shaders::ALL_SHADERS {
        total_psos += verify_shader_psos(&device, &root_sig, &compute_root_sig, shader);
    }
    let expected_psos = 15
        + usize::from(has_dashed)
        + usize::from(has_shadows) * 3
        + usize::from(aot_shaders::HAS_SHADOW_BLUR_GL10)
        + usize::from(has_effects || has_shadows) * 2
        + usize::from(has_effects) * 5
        + usize::from(has_optical) * 4
        + usize::from(has_slug)
        + usize::from(has_canvas);
    assert_eq!(
        total_psos,
        expected_psos,
        "expected {expected_psos} PSOs across {} embedded AOT shaders (has_optical={has_optical}, has_canvas={has_canvas}, has_gl10={})",
        aot_shaders::ALL_SHADERS.len(),
        aot_shaders::HAS_SHADOW_BLUR_GL10
    );

    // 负向验证 1：即使本机开启 Windows 开发者模式，零售校验函数也必须严格拒收 BYPASS 哨兵。
    let clear = &aot_shaders::SDF_CLEAR;
    let vs_bytes = clear.dxil_entries[0].dxil.expect("clear vs dxil");
    let ps_bytes = clear.dxil_entries[1].dxil.expect("clear ps dxil");
    let mut bypassed_ps = ps_bytes.to_vec();
    bypassed_ps[4..20].copy_from_slice(&DXBC_BYPASS_DIGEST);
    assert_eq!(
        validate_dxbc_container(&bypassed_ps).unwrap_err(),
        DxbcValidationError::BypassSentinelRejected,
        "retail validator must reject BYPASS DXIL regardless of OS developer mode"
    );

    // 负向验证 2：篡改非哨兵摘要字节后，零售校验与真实 D3D12 运行期必须双双拒收。
    let mut corrupted_ps = ps_bytes.to_vec();
    corrupted_ps[4] ^= 0xff;
    assert!(
        matches!(
            validate_dxbc_container(&corrupted_ps),
            Err(DxbcValidationError::ChecksumMismatch { .. })
        ),
        "retail validator must reject corrupted DXBC checksum"
    );
    let (layout_kind, rtv_format, blend) = shader_pipeline_spec("sdf_clear");
    let elements = input_elements(layout_kind);
    assert!(
        create_pso(
            &device,
            &root_sig,
            vs_bytes,
            &corrupted_ps,
            &elements,
            rtv_format,
            blend,
        )
        .is_err(),
        "D3D12 runtime must reject DXIL with corrupted DXBC checksum"
    );
}
