//! DXGI 适配器枚举、低功耗主显优先、`ResourceBindingTier >= Tier2` + `SM >= 6.0` 双重硬件门禁、
//! 一等 WARP 回退以及 DisplayConfig 色彩模式 / SDR 白点亮度探测。

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D_SHADER_MODEL_5_1, D3D_SHADER_MODEL_6_0, D3D_SHADER_MODEL_6_1, D3D_SHADER_MODEL_6_2,
    D3D_SHADER_MODEL_6_3, D3D_SHADER_MODEL_6_4, D3D_SHADER_MODEL_6_5, D3D_SHADER_MODEL_6_6,
    D3D_SHADER_MODEL_6_7, D3D_SHADER_MODEL_6_8, D3D12_FEATURE_D3D12_OPTIONS,
    D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_FEATURE_DATA_FORMAT_SUPPORT,
    D3D12_FEATURE_DATA_SHADER_MODEL, D3D12_FEATURE_FORMAT_SUPPORT, D3D12_FEATURE_SHADER_MODEL,
    D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE, D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION,
    D3D12_REQ_TEXTURE3D_U_V_OR_W_DIMENSION, D3D12_RESOURCE_BINDING_TIER_1,
    D3D12_RESOURCE_BINDING_TIER_2, D3D12_RESOURCE_BINDING_TIER_3, D3D12CreateDevice, ID3D12Device,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_FLOAT;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE,
    DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter,
    IDXGIAdapter1, IDXGIDevice, IDXGIFactory4, IDXGIFactory6,
};
use windows::core::Interface;
use zenui_gpu::{
    BackendCapabilities, ColorSpaceSupportFlags, DeviceRequest, GpuAdapterInfo, GpuError,
    HardwareGateDecision, PowerPreference, ResourceBindingTier, ShaderModel, WindowsColorMode,
    evaluate_dx12_hardware_gate,
};

use crate::conv::map_win32_error;

/// 支持的最大根常量字节数（32 个 32-bit 槽位，留足根签名 64 DWORD 预算）。
pub const MAX_ROOT_CONSTANTS_BYTES: u32 = 128;

/// 适配器硬件身份标识（用于磁盘 PSO 缓存联合键与外部纹理同卡校验）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Dx12AdapterHardwareIds {
    /// 适配器本地唯一标识符（LUID）。
    pub adapter_luid: u64,
    /// PCI 厂商 ID。
    pub vendor_id: u32,
    /// PCI 设备 ID。
    pub device_id: u32,
    /// PCI 子系统 ID。
    pub subsys_id: u32,
    /// PCI 修订号。
    pub revision: u32,
    /// 驱动版本号（64 位 `LARGE_INTEGER`，不可得时为 0）。
    pub driver_version: u64,
}

/// 经 DisplayConfig 探测得到的主显示器高级色彩模式与 SDR 白点亮度。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayColorInfo {
    /// Windows 高级色彩模式（区分 SDR / ACM WCG-SDR / HDR）。
    pub color_mode: WindowsColorMode,
    /// SDR 白点亮度（nits，标准 SDR 为 `80.0`）。
    pub sdr_white_level_nits: f32,
}

impl Default for DisplayColorInfo {
    fn default() -> Self {
        Self {
            color_mode: WindowsColorMode::Sdr,
            sdr_white_level_nits: 80.0,
        }
    }
}

pub(crate) struct SelectedDx12Adapter {
    pub(crate) factory: IDXGIFactory4,
    pub(crate) device: ID3D12Device,
    pub(crate) adapter_info: GpuAdapterInfo,
    pub(crate) hardware_ids: Dx12AdapterHardwareIds,
    pub(crate) capabilities: BackendCapabilities,
}

/// 枚举 DXGI 适配器并按 ADR-0095 / ADR-0098 双重硬件门禁创建 `ID3D12Device`。
///
/// 硬件路径优先使用 `IDXGIFactory6::EnumAdapterByGpuPreference`（默认 `MINIMUM_POWER` 低功耗主显优先），
/// 对每个非软件硬件适配器逐一校验 `ResourceBindingTier >= Tier2` 与 `HighestShaderModel >= SM 6.0`；
/// 未通过或创建失败时自动跳过并尝试下一适配器，全部硬件均不可用或请求 `force_fallback_adapter`
/// 时回退至一等 WARP 适配器（Tier 3 + SM 6.x）。
pub(crate) fn select_and_create_device(
    request: &DeviceRequest,
) -> Result<SelectedDx12Adapter, GpuError> {
    // SAFETY: `CreateDXGIFactory1` 为无前置条件的标准 DXGI COM 工厂创建调用。
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory1().map_err(|e| map_win32_error("CreateDXGIFactory1", e))? };

    if !request.force_fallback_adapter
        && let Some(selected) = try_select_hardware_adapter(&factory, request.power_preference)?
    {
        return Ok(selected);
    }

    // 回退或显式请求一等 WARP 适配器。
    // SAFETY: `EnumWarpAdapter` 枚举系统内置 WARP 软件适配器并检查硬件门禁。
    let warp_adapter: IDXGIAdapter =
        unsafe { factory.EnumWarpAdapter().map_err(|_| GpuError::NoAdapter)? };
    let warp_adapter1: IDXGIAdapter1 = warp_adapter.cast().map_err(|_| GpuError::NoAdapter)?;
    let selected =
        try_create_device_on_adapter(&factory, &warp_adapter1, true)?.ok_or(GpuError::NoAdapter)?;
    Ok(selected)
}

fn try_select_hardware_adapter(
    factory: &IDXGIFactory4,
    pref: PowerPreference,
) -> Result<Option<SelectedDx12Adapter>, GpuError> {
    let dxgi_pref = match pref {
        PowerPreference::LowPower => DXGI_GPU_PREFERENCE_MINIMUM_POWER,
        PowerPreference::HighPerformance => DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
    };

    if let Ok(factory6) = factory.cast::<IDXGIFactory6>() {
        let mut idx = 0u32;
        loop {
            // SAFETY: 按序枚举适配器，遇到 `DXGI_ERROR_NOT_FOUND` 自然终止。
            let next: windows::core::Result<IDXGIAdapter1> =
                unsafe { factory6.EnumAdapterByGpuPreference(idx, dxgi_pref) };
            idx = idx.saturating_add(1);
            let Ok(adapter) = next else {
                break;
            };
            if is_software_adapter(&adapter) {
                continue;
            }
            if let Some(selected) = try_create_device_on_adapter(factory, &adapter, false)? {
                return Ok(Some(selected));
            }
        }
        return Ok(None);
    }

    let mut idx = 0u32;
    loop {
        // SAFETY: 兼容无 `IDXGIFactory6` 的系统，退回 `EnumAdapters1`。
        let next = unsafe { factory.EnumAdapters1(idx) };
        idx = idx.saturating_add(1);
        let Ok(adapter) = next else {
            break;
        };
        if is_software_adapter(&adapter) {
            continue;
        }
        if let Some(selected) = try_create_device_on_adapter(factory, &adapter, false)? {
            return Ok(Some(selected));
        }
    }
    Ok(None)
}

/// Microsoft PCI Vendor ID（用于识别无头 Windows Server 上未置 `SOFTWARE` 标志的伪装 WARP 适配器）。
const MICROSOFT_VENDOR_ID: u32 = 0x1414;
/// Microsoft Basic Render Driver (WARP) Device ID。
const WARP_BASIC_RENDER_DEVICE_ID: u32 = 0x008C;

fn adapter_description_string(desc: &DXGI_ADAPTER_DESC1) -> String {
    let nul_pos = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    String::from_utf16_lossy(&desc.Description[..nul_pos])
}

/// 判断 DXGI 适配器是否为软件光栅器（含无头服务器上未置 `DXGI_ADAPTER_FLAG_SOFTWARE` 的伪装 WARP）。
pub(crate) fn is_software_adapter_desc(desc: &DXGI_ADAPTER_DESC1) -> bool {
    if (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0 {
        return true;
    }
    desc.VendorId == MICROSOFT_VENDOR_ID
        && (desc.DeviceId == WARP_BASIC_RENDER_DEVICE_ID
            || adapter_description_string(desc).contains("Microsoft Basic Render Driver"))
}

fn is_software_adapter(adapter: &IDXGIAdapter1) -> bool {
    // SAFETY: `GetDesc1` 返回值拷贝，无悬空指针风险。
    unsafe { adapter.GetDesc1() }
        .map(|d| is_software_adapter_desc(&d))
        .unwrap_or(true)
}

fn try_create_device_on_adapter(
    factory: &IDXGIFactory4,
    adapter: &IDXGIAdapter1,
    is_warp: bool,
) -> Result<Option<SelectedDx12Adapter>, GpuError> {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: `adapter` 为有效 COM 对象；失败时返回 `Err` 由上层跳过继续探测下一适配器。
    let hr = unsafe { D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_11_0, &mut device) };
    if hr.is_err() {
        return Ok(None);
    }
    let Some(device) = device else {
        return Ok(None);
    };

    let (binding_tier, highest_sm) = query_hardware_gate_features(&device);
    if evaluate_dx12_hardware_gate(binding_tier, highest_sm) != HardwareGateDecision::Accepted {
        return Ok(None);
    }

    // SAFETY: `adapter` 有效，读取适配器描述信息。
    let desc = unsafe {
        adapter
            .GetDesc1()
            .map_err(|e| map_win32_error("IDXGIAdapter1::GetDesc1", e))?
    };
    let driver_version = query_driver_version(adapter);
    let adapter_info = build_adapter_info(&desc, driver_version, is_warp);
    let hardware_ids = Dx12AdapterHardwareIds {
        adapter_luid: pack_luid(desc.AdapterLuid.LowPart, desc.AdapterLuid.HighPart),
        vendor_id: desc.VendorId,
        device_id: desc.DeviceId,
        subsys_id: desc.SubSysId,
        revision: desc.Revision,
        driver_version,
    };
    let capabilities = probe_device_capabilities(&device);

    Ok(Some(SelectedDx12Adapter {
        factory: factory.clone(),
        device,
        adapter_info,
        hardware_ids,
        capabilities,
    }))
}

fn query_hardware_gate_features(device: &ID3D12Device) -> (ResourceBindingTier, ShaderModel) {
    let mut opts = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: 传入与 `D3D12_FEATURE_D3D12_OPTIONS` 精确匹配的可写结构体指针与字节长度。
    let opts_ok = unsafe {
        device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS,
                (&raw mut opts).cast(),
                std::mem::size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
            )
            .is_ok()
    };
    let tier = if !opts_ok {
        ResourceBindingTier::Tier1
    } else if opts.ResourceBindingTier == D3D12_RESOURCE_BINDING_TIER_3 {
        ResourceBindingTier::Tier3
    } else if opts.ResourceBindingTier == D3D12_RESOURCE_BINDING_TIER_2 {
        ResourceBindingTier::Tier2
    } else if opts.ResourceBindingTier == D3D12_RESOURCE_BINDING_TIER_1 {
        ResourceBindingTier::Tier1
    } else if opts.ResourceBindingTier.0 > D3D12_RESOURCE_BINDING_TIER_3.0 {
        ResourceBindingTier::Tier3
    } else {
        ResourceBindingTier::Tier1
    };

    let mut sm = D3D12_FEATURE_DATA_SHADER_MODEL {
        HighestShaderModel: D3D_SHADER_MODEL_6_0,
    };
    // SAFETY: 传入与 `D3D12_FEATURE_SHADER_MODEL` 精确匹配的可写结构体指针与字节长度。
    let sm_ok = unsafe {
        device
            .CheckFeatureSupport(
                D3D12_FEATURE_SHADER_MODEL,
                (&raw mut sm).cast(),
                std::mem::size_of::<D3D12_FEATURE_DATA_SHADER_MODEL>() as u32,
            )
            .is_ok()
    };
    let shader_model = if !sm_ok {
        ShaderModel::SM_5_1
    } else {
        decode_shader_model(sm.HighestShaderModel)
    };
    (tier, shader_model)
}

fn decode_shader_model(sm: windows::Win32::Graphics::Direct3D12::D3D_SHADER_MODEL) -> ShaderModel {
    if sm == D3D_SHADER_MODEL_5_1 {
        ShaderModel::SM_5_1
    } else if sm == D3D_SHADER_MODEL_6_0 {
        ShaderModel::SM_6_0
    } else if sm == D3D_SHADER_MODEL_6_1 {
        ShaderModel::new(6, 1)
    } else if sm == D3D_SHADER_MODEL_6_2 {
        ShaderModel::new(6, 2)
    } else if sm == D3D_SHADER_MODEL_6_3 {
        ShaderModel::new(6, 3)
    } else if sm == D3D_SHADER_MODEL_6_4 {
        ShaderModel::new(6, 4)
    } else if sm == D3D_SHADER_MODEL_6_5 {
        ShaderModel::new(6, 5)
    } else if sm == D3D_SHADER_MODEL_6_6 {
        ShaderModel::SM_6_6
    } else if sm == D3D_SHADER_MODEL_6_7 {
        ShaderModel::new(6, 7)
    } else if sm == D3D_SHADER_MODEL_6_8 {
        ShaderModel::new(6, 8)
    } else if sm.0 >= D3D_SHADER_MODEL_6_0.0 {
        let major = ((sm.0 >> 4) & 0x0F) as u8;
        let minor = (sm.0 & 0x0F) as u8;
        ShaderModel::new(major.max(6), minor)
    } else {
        ShaderModel::SM_5_1
    }
}

fn probe_device_capabilities(device: &ID3D12Device) -> BackendCapabilities {
    let mut r16f = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: DXGI_FORMAT_R16_FLOAT,
        ..Default::default()
    };
    // SAFETY: 传入与 `D3D12_FEATURE_FORMAT_SUPPORT` 精确匹配的可写结构体指针与字节长度。
    let r16_float_linear_filtering = unsafe {
        device
            .CheckFeatureSupport(
                D3D12_FEATURE_FORMAT_SUPPORT,
                (&raw mut r16f).cast(),
                std::mem::size_of::<D3D12_FEATURE_DATA_FORMAT_SUPPORT>() as u32,
            )
            .is_ok()
            && (r16f.Support1.0 & D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE.0) != 0
    };

    BackendCapabilities {
        max_texture_dimension_2d: D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION,
        max_texture_dimension_3d: D3D12_REQ_TEXTURE3D_U_V_OR_W_DIMENSION,
        min_uniform_buffer_offset_alignment: 256,
        min_storage_buffer_offset_alignment: 16,
        max_root_constants_bytes: MAX_ROOT_CONSTANTS_BYTES,
        r16_float_linear_filtering,
        // Direct3D 12 硬件功能级 11_0+ 全量原生支持双源混合（`SRC1_COLOR` / `INV_SRC1_COLOR`）。
        dual_source_blending: true,
        compute_shaders: true,
        placed_heap_aliasing: true,
        // DXGI `IDXGISwapChain3` 支持 `sRGB8`、`LinearScRgb` 与 `PqBt2020`；
        // 具体输出是否支持 `PQ_BT2020` 呈现由 `Dx12Surface` 在建链/重配时经 `CheckColorSpaceSupport` 验证并自动回退。
        color_space_support: ColorSpaceSupportFlags::LEGACY_SRGB8
            | ColorSpaceSupportFlags::LINEAR_SC_RGB
            | ColorSpaceSupportFlags::PQ_BT2020,
    }
}

fn query_driver_version(adapter: &IDXGIAdapter1) -> u64 {
    // SAFETY: DXGI 规范要求 `CheckInterfaceSupport` 传入 `IDXGIDevice::IID` 查询用户态驱动 64 位版本号。
    unsafe {
        adapter
            .CheckInterfaceSupport(&IDXGIDevice::IID)
            .map(|v| v as u64)
            .unwrap_or(0)
    }
}

fn build_adapter_info(
    desc: &DXGI_ADAPTER_DESC1,
    driver_version: u64,
    is_warp: bool,
) -> GpuAdapterInfo {
    let name = adapter_description_string(desc);
    let is_sw = is_warp || is_software_adapter_desc(desc);
    let device_type = if is_sw {
        "Cpu"
    } else if desc.DedicatedVideoMemory == 0 {
        "IntegratedGpu"
    } else {
        "DiscreteGpu"
    };
    let v0 = (driver_version >> 48) & 0xFFFF;
    let v1 = (driver_version >> 32) & 0xFFFF;
    let v2 = (driver_version >> 16) & 0xFFFF;
    let v3 = driver_version & 0xFFFF;
    GpuAdapterInfo {
        name,
        backend: String::from("Dx12"),
        device_type: String::from(device_type),
        driver: format!("dx12-pci-{:04x}:{:04x}", desc.VendorId, desc.DeviceId),
        driver_info: format!("{v0}.{v1}.{v2}.{v3}"),
        fallback: is_sw,
    }
}

const fn pack_luid(low: u32, high: i32) -> u64 {
    (low as u64) | ((high as u32 as u64) << 32)
}

/// 经 Win32 DisplayConfig 探测当前主活动显示路径的高级色彩模式与 SDR 白点亮度。
///
/// 区分常规 SDR、Win11 ACM 宽色域 SDR（`WideColorGamutSdr`）与 HDR（`Hdr`）；
/// 无头会话或系统无活动显示器时安全返回默认值（`Sdr`, `80.0` nits）。
#[must_use]
pub fn probe_primary_display_color_info() -> DisplayColorInfo {
    probe_display_color_info_for_origin(0, 0)
}

/// 经 Win32 DisplayConfig 探测指定桌面源坐标 `(origin_x, origin_y)` 对应显示器的高级色彩模式与 SDR 白点亮度。
///
/// 多显示器环境下调用方可先由 `GetMonitorInfoW` 读取窗口所在显示器的 `rcMonitor.(left, top)` 再传入本函数；
/// 未命中目标源坐标时回退主显示器 `(0, 0)` 或首条活动路径，无活动显示器时返回 `(Sdr, 80.0)`。
#[must_use]
pub fn probe_display_color_info_for_origin(origin_x: i32, origin_y: i32) -> DisplayColorInfo {
    let mut path_count = 0u32;
    let mut mode_count = 0u32;
    // SAFETY: 查询活动显示路径缓冲区尺寸，返回 `ERROR_SUCCESS` 时计数有效。
    let size_err = unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
    };
    if size_err != ERROR_SUCCESS || path_count == 0 {
        return DisplayColorInfo::default();
    }

    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    // SAFETY: `paths` 与 `modes` 缓冲区长度与传入计数一致。
    let query_err = unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
    };
    if query_err != ERROR_SUCCESS || path_count == 0 {
        return DisplayColorInfo::default();
    }

    let active_paths = &paths[..path_count as usize];
    let find_by_origin = |ox: i32, oy: i32| {
        active_paths.iter().find(|p| {
            // SAFETY: 仅在索引有效且 `infoType == SOURCE` 时读取 `Anonymous.sourceMode`。
            unsafe {
                let idx = p.sourceInfo.Anonymous.modeInfoIdx as usize;
                idx < mode_count as usize
                    && modes[idx].infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                    && modes[idx].Anonymous.sourceMode.position.x == ox
                    && modes[idx].Anonymous.sourceMode.position.y == oy
            }
        })
    };
    // 优先匹配目标显示器源坐标，再回退主显示器 `(0, 0)`，最后回退首条活动路径。
    let primary_path = find_by_origin(origin_x, origin_y)
        .or_else(|| find_by_origin(0, 0))
        .unwrap_or(&active_paths[0]);

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct DisplayConfigAdvancedColorInfo {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        value: u32,
        color_encoding: i32,
        bits_per_color_channel: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct DisplayConfigAdvancedColorInfo2 {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
        value: u32,
        color_encoding: i32,
        bits_per_color_channel: u32,
        active_color_mode: i32,
    }

    const DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2: i32 = 15;
    let target = primary_path.targetInfo;
    let mut color_info2 = DisplayConfigAdvancedColorInfo2 {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(
                DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2,
            ),
            size: std::mem::size_of::<DisplayConfigAdvancedColorInfo2>() as u32,
            adapterId: target.adapterId,
            id: target.id,
        },
        ..Default::default()
    };
    // SAFETY: `DisplayConfigAdvancedColorInfo2` 内存布局与 Windows 11 24H2 SDK
    // `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2` 逐字节一致；旧版 Windows 返回非零并自动回退 v1。
    let color_status2 = unsafe { DisplayConfigGetDeviceInfo(&mut color_info2.header) };
    let color_mode = if color_status2 == 0 {
        match color_info2.active_color_mode {
            2 => WindowsColorMode::Hdr,
            1 => WindowsColorMode::WideColorGamutSdr,
            _ => WindowsColorMode::Sdr,
        }
    } else {
        let mut color_info = DisplayConfigAdvancedColorInfo {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: std::mem::size_of::<DisplayConfigAdvancedColorInfo>() as u32,
                adapterId: target.adapterId,
                id: target.id,
            },
            ..Default::default()
        };
        // SAFETY: `DisplayConfigAdvancedColorInfo` 内存布局与 Windows SDK `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO` 逐字节一致。
        let color_status = unsafe { DisplayConfigGetDeviceInfo(&mut color_info.header) };
        if color_status == 0 {
            let bits = color_info.value;
            let advanced_enabled = (bits & (1 << 1)) != 0;
            let wide_color_enforced = (bits & (1 << 2)) != 0;
            if advanced_enabled && !wide_color_enforced {
                WindowsColorMode::Hdr
            } else if wide_color_enforced {
                WindowsColorMode::WideColorGamutSdr
            } else {
                WindowsColorMode::Sdr
            }
        } else {
            WindowsColorMode::Sdr
        }
    };

    let mut sdr_white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
            size: std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
            adapterId: target.adapterId,
            id: target.id,
        },
        SDRWhiteLevel: 1000,
    };
    // SAFETY: `sdr_white.header.size` 精确匹配结构体尺寸。
    let white_status = unsafe { DisplayConfigGetDeviceInfo(&mut sdr_white.header) };
    let sdr_white_level_nits = if white_status == 0 && sdr_white.SDRWhiteLevel > 0 {
        // DisplayConfig 以 1000 表示标准 80 nits，线性缩放至物理亮度。
        ((sdr_white.SDRWhiteLevel as f32) / 1000.0 * 80.0).clamp(80.0, 1000.0)
    } else {
        80.0
    };

    DisplayColorInfo {
        color_mode,
        sdr_white_level_nits,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc_with(
        vendor_id: u32,
        device_id: u32,
        flags: u32,
        name: &str,
        dedicated_vram: usize,
    ) -> DXGI_ADAPTER_DESC1 {
        let mut desc = DXGI_ADAPTER_DESC1 {
            VendorId: vendor_id,
            DeviceId: device_id,
            Flags: flags,
            DedicatedVideoMemory: dedicated_vram,
            ..Default::default()
        };
        for (slot, code_unit) in desc.Description.iter_mut().zip(name.encode_utf16()) {
            *slot = code_unit;
        }
        desc
    }

    #[test]
    fn software_adapter_filter_catches_flag_and_headless_unflagged_warp() {
        let flagged_sw = desc_with(
            MICROSOFT_VENDOR_ID,
            WARP_BASIC_RENDER_DEVICE_ID,
            DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32,
            "Microsoft Basic Render Driver",
            0,
        );
        assert!(is_software_adapter_desc(&flagged_sw));

        // 无头 Windows Server 上 DXGI 额外暴露的伪装 WARP（不置 `SOFTWARE` 标志）。
        let lying_warp_by_id = desc_with(
            MICROSOFT_VENDOR_ID,
            WARP_BASIC_RENDER_DEVICE_ID,
            0,
            "Basic Render",
            0,
        );
        assert!(is_software_adapter_desc(&lying_warp_by_id));
        let lying_info = build_adapter_info(&lying_warp_by_id, 0, false);
        assert!(lying_info.fallback);
        assert_eq!(lying_info.device_type, "Cpu");

        let lying_warp_by_name = desc_with(
            MICROSOFT_VENDOR_ID,
            0,
            0,
            "Microsoft Basic Render Driver",
            0,
        );
        assert!(is_software_adapter_desc(&lying_warp_by_name));

        let discrete_hw = desc_with(0x10DE, 0x2684, 0, "NVIDIA GeForce RTX 4090", 1 << 30);
        assert!(!is_software_adapter_desc(&discrete_hw));
        let hw_info = build_adapter_info(&discrete_hw, 0, false);
        assert!(!hw_info.fallback);
        assert_eq!(hw_info.device_type, "DiscreteGpu");

        let non_warp_ms = desc_with(MICROSOFT_VENDOR_ID, 0x9999, 0, "Custom Display", 0);
        assert!(!is_software_adapter_desc(&non_warp_ms));
    }
}
