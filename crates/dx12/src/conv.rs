//! `zenui-gpu` 值类型与 Win32 D3D12 / DXGI 结构体之间的无损映射及错误归一化。

use windows::Win32::Foundation::E_OUTOFMEMORY;
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND, D3D12_BLEND_DEST_ALPHA, D3D12_BLEND_DEST_COLOR, D3D12_BLEND_INV_DEST_ALPHA,
    D3D12_BLEND_INV_DEST_COLOR, D3D12_BLEND_INV_SRC_ALPHA, D3D12_BLEND_INV_SRC_COLOR,
    D3D12_BLEND_INV_SRC1_ALPHA, D3D12_BLEND_INV_SRC1_COLOR, D3D12_BLEND_ONE, D3D12_BLEND_OP,
    D3D12_BLEND_OP_ADD, D3D12_BLEND_OP_MAX, D3D12_BLEND_OP_MIN, D3D12_BLEND_OP_REV_SUBTRACT,
    D3D12_BLEND_OP_SUBTRACT, D3D12_BLEND_SRC_ALPHA, D3D12_BLEND_SRC_COLOR, D3D12_BLEND_SRC1_ALPHA,
    D3D12_BLEND_SRC1_COLOR, D3D12_BLEND_ZERO, D3D12_COLOR_WRITE_ENABLE_ALPHA,
    D3D12_COLOR_WRITE_ENABLE_BLUE, D3D12_COLOR_WRITE_ENABLE_GREEN, D3D12_COLOR_WRITE_ENABLE_RED,
    D3D12_COMPARISON_FUNC, D3D12_COMPARISON_FUNC_ALWAYS, D3D12_COMPARISON_FUNC_EQUAL,
    D3D12_COMPARISON_FUNC_GREATER, D3D12_COMPARISON_FUNC_GREATER_EQUAL, D3D12_COMPARISON_FUNC_LESS,
    D3D12_COMPARISON_FUNC_LESS_EQUAL, D3D12_COMPARISON_FUNC_NEVER, D3D12_COMPARISON_FUNC_NOT_EQUAL,
    D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_WRITE_MASK_ALL, D3D12_DEPTH_WRITE_MASK_ZERO,
    D3D12_FILTER, D3D12_FILTER_MIN_LINEAR_MAG_MIP_POINT,
    D3D12_FILTER_MIN_LINEAR_MAG_POINT_MIP_LINEAR, D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT,
    D3D12_FILTER_MIN_MAG_MIP_LINEAR, D3D12_FILTER_MIN_MAG_MIP_POINT,
    D3D12_FILTER_MIN_MAG_POINT_MIP_LINEAR, D3D12_FILTER_MIN_POINT_MAG_LINEAR_MIP_POINT,
    D3D12_FILTER_MIN_POINT_MAG_MIP_LINEAR, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
    D3D12_HEAP_FLAGS, D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
    D3D12_RENDER_TARGET_BLEND_DESC, D3D12_RESOURCE_DIMENSION, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_DEPTH_READ, D3D12_RESOURCE_STATE_DEPTH_WRITE,
    D3D12_RESOURCE_STATE_INDEX_BUFFER, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PRESENT,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER, D3D12_RESOURCE_STATES, D3D12_SAMPLER_DESC,
    D3D12_SHADER_VISIBILITY, D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_PIXEL,
    D3D12_SHADER_VISIBILITY_VERTEX, D3D12_TEXTURE_ADDRESS_MODE, D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    D3D12_TEXTURE_ADDRESS_MODE_MIRROR, D3D12_TEXTURE_ADDRESS_MODE_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE, DXGI_ALPHA_MODE_IGNORE, DXGI_ALPHA_MODE_PREMULTIPLIED,
    DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_TYPE, DXGI_FORMAT,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_D16_UNORM,
    DXGI_FORMAT_D24_UNORM_S8_UINT, DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16_FLOAT,
    DXGI_FORMAT_R16_TYPELESS, DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UINT,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R24_UNORM_X8_TYPELESS, DXGI_FORMAT_R24G8_TYPELESS,
    DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_UINT,
    DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32G32_UINT, DXGI_FORMAT_R32G32B32_FLOAT,
    DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32B32A32_UINT,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR, DXGI_ERROR_INVALID_CALL,
};
use windows::core::HRESULT;
use zenui_gpu::{
    AddressMode, BlendFactor, BlendMode, BlendOperation, ColorSpace, ColorWrites, CompareFunction,
    DepthStencilState, DeviceLossReason, FilterMode, GpuError, IndexFormat, PrimitiveTopology,
    ResourceState, SamplerDescriptor, ShaderStageFlags, SurfaceAlphaMode, TextureDimension,
    TextureFormat, TextureUsages, TransientHeapClass, VertexFormat,
};

/// 将逻辑纹理格式映射为底层的 D3D12 纹理资源创建格式。
///
/// 深度格式同时声明 `TEXTURE_BINDING` 时须以对应的 `TYPELESS` 资源格式创建，
/// 使 DSV 与 SRV 均可合法绑定同一底层纹理。
pub fn to_dxgi_resource_format(format: TextureFormat, usage: TextureUsages) -> DXGI_FORMAT {
    // D3D12 禁止非 `ALLOW_DEPTH_STENCIL` 资源直接使用 `DXGI_FORMAT_D*` 深度格式，采样深度亦须使用 `TYPELESS`。
    let typeless_depth = format.is_depth()
        && (usage.contains(TextureUsages::TEXTURE_BINDING)
            || !usage.contains(TextureUsages::RENDER_ATTACHMENT));
    match format {
        TextureFormat::R8Unorm => DXGI_FORMAT_R8_UNORM,
        TextureFormat::Rgba8Unorm => DXGI_FORMAT_R8G8B8A8_UNORM,
        TextureFormat::Bgra8Unorm => DXGI_FORMAT_B8G8R8A8_UNORM,
        TextureFormat::Bgra8UnormSrgb => DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
        TextureFormat::R16Float => DXGI_FORMAT_R16_FLOAT,
        TextureFormat::Rgba16Float => DXGI_FORMAT_R16G16B16A16_FLOAT,
        TextureFormat::Rgb10a2Unorm => DXGI_FORMAT_R10G10B10A2_UNORM,
        TextureFormat::Rg16Uint => DXGI_FORMAT_R16G16_UINT,
        TextureFormat::R32Uint => DXGI_FORMAT_R32_UINT,
        TextureFormat::Depth16Unorm if typeless_depth => DXGI_FORMAT_R16_TYPELESS,
        TextureFormat::Depth16Unorm => DXGI_FORMAT_D16_UNORM,
        TextureFormat::Depth24Plus if typeless_depth => DXGI_FORMAT_R24G8_TYPELESS,
        TextureFormat::Depth24Plus => DXGI_FORMAT_D24_UNORM_S8_UINT,
        TextureFormat::Depth32Float if typeless_depth => DXGI_FORMAT_R32_TYPELESS,
        TextureFormat::Depth32Float => DXGI_FORMAT_D32_FLOAT,
    }
}

/// 将纹理格式映射为 RTV / DSV / PSO 输出附件格式。
pub const fn to_dxgi_view_format(format: TextureFormat) -> DXGI_FORMAT {
    match format {
        TextureFormat::R8Unorm => DXGI_FORMAT_R8_UNORM,
        TextureFormat::Rgba8Unorm => DXGI_FORMAT_R8G8B8A8_UNORM,
        TextureFormat::Bgra8Unorm => DXGI_FORMAT_B8G8R8A8_UNORM,
        TextureFormat::Bgra8UnormSrgb => DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
        TextureFormat::R16Float => DXGI_FORMAT_R16_FLOAT,
        TextureFormat::Rgba16Float => DXGI_FORMAT_R16G16B16A16_FLOAT,
        TextureFormat::Rgb10a2Unorm => DXGI_FORMAT_R10G10B10A2_UNORM,
        TextureFormat::Rg16Uint => DXGI_FORMAT_R16G16_UINT,
        TextureFormat::R32Uint => DXGI_FORMAT_R32_UINT,
        TextureFormat::Depth16Unorm => DXGI_FORMAT_D16_UNORM,
        TextureFormat::Depth24Plus => DXGI_FORMAT_D24_UNORM_S8_UINT,
        TextureFormat::Depth32Float => DXGI_FORMAT_D32_FLOAT,
    }
}

/// 将纹理格式映射为着色器只读采样视图（SRV）格式（深度格式转为对应的非深度采样格式）。
pub const fn to_dxgi_srv_format(format: TextureFormat) -> DXGI_FORMAT {
    match format {
        TextureFormat::Depth16Unorm => DXGI_FORMAT_R16_UNORM,
        TextureFormat::Depth24Plus => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        TextureFormat::Depth32Float => DXGI_FORMAT_R32_FLOAT,
        other => to_dxgi_view_format(other),
    }
}

/// 将顶点属性格式映射为 DXGI 格式及其单属性字节宽度。
pub const fn to_dxgi_vertex_format(format: VertexFormat) -> (DXGI_FORMAT, u64) {
    match format {
        VertexFormat::Float32x2 => (DXGI_FORMAT_R32G32_FLOAT, 8),
        VertexFormat::Float32x3 => (DXGI_FORMAT_R32G32B32_FLOAT, 12),
        VertexFormat::Float32x4 => (DXGI_FORMAT_R32G32B32A32_FLOAT, 16),
        VertexFormat::Uint32 => (DXGI_FORMAT_R32_UINT, 4),
        VertexFormat::Uint32x2 => (DXGI_FORMAT_R32G32_UINT, 8),
        VertexFormat::Uint32x4 => (DXGI_FORMAT_R32G32B32A32_UINT, 16),
        VertexFormat::Unorm8x4 => (DXGI_FORMAT_R8G8B8A8_UNORM, 4),
    }
}

/// 将索引格式映射为 DXGI 格式与单索引字节数。
pub const fn to_dxgi_index_format(format: IndexFormat) -> (DXGI_FORMAT, u64) {
    match format {
        IndexFormat::Uint16 => (
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_UINT,
            2,
        ),
        IndexFormat::Uint32 => (DXGI_FORMAT_R32_UINT, 4),
    }
}

/// 将纹理维度映射为 D3D12 资源维度。
pub const fn to_d3d12_dimension(dim: TextureDimension) -> D3D12_RESOURCE_DIMENSION {
    match dim {
        TextureDimension::D2 => D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        TextureDimension::D3 => D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    }
}

/// 将图元拓扑映射为 PSO 拓扑类与 IA 拓扑值。
pub const fn to_d3d12_topology(
    topology: PrimitiveTopology,
) -> (D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D_PRIMITIVE_TOPOLOGY) {
    match topology {
        PrimitiveTopology::TriangleList => (
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
        ),
        PrimitiveTopology::TriangleStrip => (
            D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
        ),
    }
}

/// 将颜色通道混合因子映射为 D3D12 枚举。
pub const fn to_d3d12_blend(factor: BlendFactor) -> D3D12_BLEND {
    match factor {
        BlendFactor::Zero => D3D12_BLEND_ZERO,
        BlendFactor::One => D3D12_BLEND_ONE,
        BlendFactor::Src => D3D12_BLEND_SRC_COLOR,
        BlendFactor::OneMinusSrc => D3D12_BLEND_INV_SRC_COLOR,
        BlendFactor::SrcAlpha => D3D12_BLEND_SRC_ALPHA,
        BlendFactor::OneMinusSrcAlpha => D3D12_BLEND_INV_SRC_ALPHA,
        BlendFactor::Dst => D3D12_BLEND_DEST_COLOR,
        BlendFactor::OneMinusDst => D3D12_BLEND_INV_DEST_COLOR,
        BlendFactor::DstAlpha => D3D12_BLEND_DEST_ALPHA,
        BlendFactor::OneMinusDstAlpha => D3D12_BLEND_INV_DEST_ALPHA,
        BlendFactor::Src1 => D3D12_BLEND_SRC1_COLOR,
        BlendFactor::OneMinusSrc1 => D3D12_BLEND_INV_SRC1_COLOR,
    }
}

/// 将 Alpha 通道混合因子映射为合法 D3D12 Alpha 枚举（D3D12 禁止在 `SrcBlendAlpha`/`DestBlendAlpha` 使用 `*_COLOR`）。
pub const fn to_d3d12_alpha_blend(factor: BlendFactor) -> D3D12_BLEND {
    match factor {
        BlendFactor::Zero => D3D12_BLEND_ZERO,
        BlendFactor::One => D3D12_BLEND_ONE,
        BlendFactor::Src | BlendFactor::SrcAlpha => D3D12_BLEND_SRC_ALPHA,
        BlendFactor::OneMinusSrc | BlendFactor::OneMinusSrcAlpha => D3D12_BLEND_INV_SRC_ALPHA,
        BlendFactor::Dst | BlendFactor::DstAlpha => D3D12_BLEND_DEST_ALPHA,
        BlendFactor::OneMinusDst | BlendFactor::OneMinusDstAlpha => D3D12_BLEND_INV_DEST_ALPHA,
        BlendFactor::Src1 => D3D12_BLEND_SRC1_ALPHA,
        BlendFactor::OneMinusSrc1 => D3D12_BLEND_INV_SRC1_ALPHA,
    }
}

/// 将混合算子映射为 D3D12 枚举。
pub const fn to_d3d12_blend_op(op: BlendOperation) -> D3D12_BLEND_OP {
    match op {
        BlendOperation::Add => D3D12_BLEND_OP_ADD,
        BlendOperation::Subtract => D3D12_BLEND_OP_SUBTRACT,
        BlendOperation::ReverseSubtract => D3D12_BLEND_OP_REV_SUBTRACT,
        BlendOperation::Min => D3D12_BLEND_OP_MIN,
        BlendOperation::Max => D3D12_BLEND_OP_MAX,
    }
}

/// 将颜色写入通道掩码映射为 D3D12 位标志。
pub const fn to_d3d12_write_mask(mask: ColorWrites) -> u8 {
    let mut out = 0u8;
    if mask.contains(ColorWrites::RED) {
        out |= D3D12_COLOR_WRITE_ENABLE_RED.0 as u8;
    }
    if mask.contains(ColorWrites::GREEN) {
        out |= D3D12_COLOR_WRITE_ENABLE_GREEN.0 as u8;
    }
    if mask.contains(ColorWrites::BLUE) {
        out |= D3D12_COLOR_WRITE_ENABLE_BLUE.0 as u8;
    }
    if mask.contains(ColorWrites::ALPHA) {
        out |= D3D12_COLOR_WRITE_ENABLE_ALPHA.0 as u8;
    }
    out
}

/// 将 [`BlendMode`] 与写入掩码映射为 `D3D12_RENDER_TARGET_BLEND_DESC`。
pub fn to_d3d12_rt_blend(
    mode: BlendMode,
    write_mask: ColorWrites,
) -> D3D12_RENDER_TARGET_BLEND_DESC {
    let mask = to_d3d12_write_mask(write_mask);
    match mode.to_blend_state() {
        None => D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: false.into(),
            LogicOpEnable: false.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: mask,
            ..Default::default()
        },
        Some(state) => D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            LogicOpEnable: false.into(),
            SrcBlend: to_d3d12_blend(state.color.src_factor),
            DestBlend: to_d3d12_blend(state.color.dst_factor),
            BlendOp: to_d3d12_blend_op(state.color.operation),
            SrcBlendAlpha: to_d3d12_alpha_blend(state.alpha.src_factor),
            DestBlendAlpha: to_d3d12_alpha_blend(state.alpha.dst_factor),
            BlendOpAlpha: to_d3d12_blend_op(state.alpha.operation),
            RenderTargetWriteMask: mask,
            ..Default::default()
        },
    }
}

/// 将深度比较函数映射为 D3D12 枚举。
pub const fn to_d3d12_compare(func: CompareFunction) -> D3D12_COMPARISON_FUNC {
    match func {
        CompareFunction::Never => D3D12_COMPARISON_FUNC_NEVER,
        CompareFunction::Less => D3D12_COMPARISON_FUNC_LESS,
        CompareFunction::Equal => D3D12_COMPARISON_FUNC_EQUAL,
        CompareFunction::LessEqual => D3D12_COMPARISON_FUNC_LESS_EQUAL,
        CompareFunction::Greater => D3D12_COMPARISON_FUNC_GREATER,
        CompareFunction::NotEqual => D3D12_COMPARISON_FUNC_NOT_EQUAL,
        CompareFunction::GreaterEqual => D3D12_COMPARISON_FUNC_GREATER_EQUAL,
        CompareFunction::Always => D3D12_COMPARISON_FUNC_ALWAYS,
    }
}

/// 将深度状态映射为 `D3D12_DEPTH_STENCIL_DESC`。
pub fn to_d3d12_depth_stencil(ds: Option<DepthStencilState>) -> D3D12_DEPTH_STENCIL_DESC {
    match ds {
        None => D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: false.into(),
            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
            DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
            StencilEnable: false.into(),
            ..Default::default()
        },
        Some(s) => D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: true.into(),
            DepthWriteMask: if s.depth_write_enabled {
                D3D12_DEPTH_WRITE_MASK_ALL
            } else {
                D3D12_DEPTH_WRITE_MASK_ZERO
            },
            DepthFunc: to_d3d12_compare(s.depth_compare),
            StencilEnable: false.into(),
            ..Default::default()
        },
    }
}

/// 将寻址模式映射为 D3D12 枚举。
pub const fn to_d3d12_address(mode: AddressMode) -> D3D12_TEXTURE_ADDRESS_MODE {
    match mode {
        AddressMode::ClampToEdge => D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressMode::Repeat => D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressMode::MirrorRepeat => D3D12_TEXTURE_ADDRESS_MODE_MIRROR,
    }
}

/// 将非比较采样器描述映射为 `D3D12_SAMPLER_DESC`（零比较采样器）。
pub fn to_d3d12_sampler_desc(desc: &SamplerDescriptor<'_>) -> D3D12_SAMPLER_DESC {
    let filter: D3D12_FILTER = match (desc.min_filter, desc.mag_filter, desc.mipmap_filter) {
        (FilterMode::Nearest, FilterMode::Nearest, FilterMode::Nearest) => {
            D3D12_FILTER_MIN_MAG_MIP_POINT
        }
        (FilterMode::Nearest, FilterMode::Nearest, FilterMode::Linear) => {
            D3D12_FILTER_MIN_MAG_POINT_MIP_LINEAR
        }
        (FilterMode::Nearest, FilterMode::Linear, FilterMode::Nearest) => {
            D3D12_FILTER_MIN_POINT_MAG_LINEAR_MIP_POINT
        }
        (FilterMode::Nearest, FilterMode::Linear, FilterMode::Linear) => {
            D3D12_FILTER_MIN_POINT_MAG_MIP_LINEAR
        }
        (FilterMode::Linear, FilterMode::Nearest, FilterMode::Nearest) => {
            D3D12_FILTER_MIN_LINEAR_MAG_MIP_POINT
        }
        (FilterMode::Linear, FilterMode::Nearest, FilterMode::Linear) => {
            D3D12_FILTER_MIN_LINEAR_MAG_POINT_MIP_LINEAR
        }
        (FilterMode::Linear, FilterMode::Linear, FilterMode::Nearest) => {
            D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT
        }
        (FilterMode::Linear, FilterMode::Linear, FilterMode::Linear) => {
            D3D12_FILTER_MIN_MAG_MIP_LINEAR
        }
    };
    D3D12_SAMPLER_DESC {
        Filter: filter,
        AddressU: to_d3d12_address(desc.address_mode_u),
        AddressV: to_d3d12_address(desc.address_mode_v),
        AddressW: to_d3d12_address(desc.address_mode_w),
        MipLODBias: 0.0,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        BorderColor: [0.0; 4],
        MinLOD: 0.0,
        MaxLOD: f32::MAX,
    }
}

/// 将逻辑资源同步状态映射为 D3D12 资源状态位掩码。
pub const fn to_d3d12_resource_state(state: ResourceState) -> D3D12_RESOURCE_STATES {
    match state {
        ResourceState::Common => D3D12_RESOURCE_STATE_COMMON,
        ResourceState::RenderTarget => D3D12_RESOURCE_STATE_RENDER_TARGET,
        ResourceState::DepthWrite => D3D12_RESOURCE_STATE_DEPTH_WRITE,
        ResourceState::DepthRead => D3D12_RESOURCE_STATE_DEPTH_READ,
        ResourceState::ShaderResource => D3D12_RESOURCE_STATES(
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0
                | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
        ),
        ResourceState::CopySource => D3D12_RESOURCE_STATE_COPY_SOURCE,
        ResourceState::CopyDest => D3D12_RESOURCE_STATE_COPY_DEST,
        ResourceState::Present => D3D12_RESOURCE_STATE_PRESENT,
        ResourceState::VertexOrConstantBuffer => D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER,
        ResourceState::IndexBuffer => D3D12_RESOURCE_STATE_INDEX_BUFFER,
        ResourceState::UnorderedAccess => D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    }
}

/// 将着色器阶段可见性映射为 D3D12 根参数可见性。
pub const fn to_d3d12_visibility(vis: ShaderStageFlags) -> D3D12_SHADER_VISIBILITY {
    let has_v = vis.contains(ShaderStageFlags::VERTEX);
    let has_f = vis.contains(ShaderStageFlags::FRAGMENT);
    let has_c = vis.contains(ShaderStageFlags::COMPUTE);
    match (has_v, has_f, has_c) {
        (true, false, false) => D3D12_SHADER_VISIBILITY_VERTEX,
        (false, true, false) => D3D12_SHADER_VISIBILITY_PIXEL,
        _ => D3D12_SHADER_VISIBILITY_ALL,
    }
}

/// 将 `D3D12_RESOURCE_HEAP_TIER_1` 三类互斥堆枚举映射为精确的 D3D12 堆标志。
pub const fn to_d3d12_heap_class_flags(class: TransientHeapClass) -> D3D12_HEAP_FLAGS {
    match class {
        TransientHeapClass::BuffersOnly => D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        TransientHeapClass::NonRtDsTexturesOnly => D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
        TransientHeapClass::RtDsTexturesOnly => D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
    }
}

/// 将每表面色彩空间契约映射为 DXGI 色彩空间枚举。
pub const fn to_dxgi_color_space(cs: ColorSpace) -> Option<DXGI_COLOR_SPACE_TYPE> {
    match cs {
        ColorSpace::LegacySrgb8 => Some(DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709),
        ColorSpace::LinearScRgb => Some(DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709),
        ColorSpace::PqBt2020 => Some(DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020),
        ColorSpace::LinearEdr => None,
    }
}

/// 将表面透明模式映射为 DXGI Alpha 模式。
pub const fn to_dxgi_alpha_mode(mode: SurfaceAlphaMode) -> DXGI_ALPHA_MODE {
    match mode {
        SurfaceAlphaMode::Opaque => DXGI_ALPHA_MODE_IGNORE,
        SurfaceAlphaMode::PreMultiplied => DXGI_ALPHA_MODE_PREMULTIPLIED,
    }
}

/// 将 D3D12 设备移除 `HRESULT` 归一化为 [`DeviceLossReason`]。
pub const fn classify_device_removed_reason(hr: HRESULT) -> DeviceLossReason {
    match hr {
        DXGI_ERROR_DEVICE_REMOVED => DeviceLossReason::Removed,
        DXGI_ERROR_DEVICE_HUNG => DeviceLossReason::Hung,
        DXGI_ERROR_DEVICE_RESET => DeviceLossReason::Reset,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR => DeviceLossReason::DriverInternalError,
        _ => DeviceLossReason::Unknown,
    }
}

/// 将 Win32 / DXGI / D3D12 错误归一化为 [`GpuError`]。
pub fn map_win32_error(context: &str, err: windows::core::Error) -> GpuError {
    let hr = err.code();
    if hr == DXGI_ERROR_DEVICE_REMOVED
        || hr == DXGI_ERROR_DEVICE_RESET
        || hr == DXGI_ERROR_DEVICE_HUNG
        || hr == DXGI_ERROR_DRIVER_INTERNAL_ERROR
    {
        return GpuError::DeviceLost {
            message: format!("{context}: {err}"),
        };
    }
    if hr == E_OUTOFMEMORY {
        return GpuError::OutOfMemory {
            message: format!("{context}: {err}"),
        };
    }
    if hr == DXGI_ERROR_INVALID_CALL {
        return GpuError::InvalidDescriptor {
            message: format!("{context}: {err}"),
        };
    }
    GpuError::Validation {
        message: format!("{context}: {err}"),
    }
}
