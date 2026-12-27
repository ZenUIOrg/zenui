//! 适配器枚举、硬件能力双重门禁、设备代际、表面获取状态与错误类型。

use std::error::Error;
use std::fmt;
use std::num::NonZeroU64;

use crate::format::{ColorSpace, ColorSpaceSupportFlags, TextureFormat};

/// 默认子分配显存块下限（4 MiB，避免驱动默认大块预提交抬高驻留内存）。
pub const DEFAULT_SUBALLOCATED_MIN_BYTES: u64 = 4 * 1024 * 1024;
/// 默认子分配显存块上限（8 MiB）。
pub const DEFAULT_SUBALLOCATED_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// 默认非采样器描述符上限，避免 DX12 默认百万槽堆预分配。
pub const DEFAULT_MAX_NON_SAMPLER_BINDINGS: u32 = 4_096;

/// 适配器功耗偏好；桌面 UI 默认优先低功耗主显以对齐 DWM 并避免唤醒休眠独显。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PowerPreference {
    /// 优先低功耗主显（对应 DXGI `MINIMUM_POWER`）。
    #[default]
    LowPower,
    /// 优先高性能独立显卡。
    HighPerformance,
}

/// 创建无头或带表面 GPU 设备的请求参数。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRequest {
    /// 适配器功耗偏好（默认低功耗主显优先）。
    pub power_preference: PowerPreference,
    /// 为 `true` 时直接选择软件回退适配器（Windows 下为一等 WARP）。
    pub force_fallback_adapter: bool,
    /// 请求的非采样器绑定上限（受适配器实际能力夹紧）。
    pub max_non_sampler_bindings: u32,
    /// 设备显存子分配块字节区间 `[min, max]`。
    pub suballocated_block_bytes: (u64, u64),
    /// 可选调试标签。
    pub label: Option<String>,
}

impl Default for DeviceRequest {
    fn default() -> Self {
        Self {
            power_preference: PowerPreference::LowPower,
            force_fallback_adapter: false,
            max_non_sampler_bindings: DEFAULT_MAX_NON_SAMPLER_BINDINGS,
            suballocated_block_bytes: (
                DEFAULT_SUBALLOCATED_MIN_BYTES,
                DEFAULT_SUBALLOCATED_MAX_BYTES,
            ),
            label: None,
        }
    }
}

/// 当前设备使用的适配器诊断信息。
///
/// 供日志、宿主诊断与设备丢失错误共享，不参与渲染能力协商。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GpuAdapterInfo {
    /// 适配器名称。
    pub name: String,
    /// 后端名称（如 `Dx12`、`Metal`、`Vulkan`）。
    pub backend: String,
    /// 设备类型（如 `IntegratedGpu`、`DiscreteGpu`、`Cpu`）。
    pub device_type: String,
    /// 驱动名称。
    pub driver: String,
    /// 驱动版本或附加信息。
    pub driver_info: String,
    /// 是否是软件回退适配器（如 WARP）。
    pub fallback: bool,
}

/// D3D12 资源绑定硬件阶位。
///
/// Naga 产出的 2048 槽采样器堆表要求至少 `Tier2`；`Tier1` 每着色器阶段采样器表上限为 16，
/// 在硬件枚举阶段须跳过并回退下一合格适配器或 WARP（`Tier3`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ResourceBindingTier {
    /// 仅支持每阶段 16 槽采样器表，不满足 2048 槽采样器堆表。
    Tier1 = 1,
    /// 支持完整采样器堆表绑定。
    Tier2 = 2,
    /// 完整无限制绑定阶位（含现代硬件与 WARP）。
    Tier3 = 3,
}

/// 着色器模型版本号（如 SM 6.0）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShaderModel {
    /// 主版本号。
    pub major: u8,
    /// 次版本号。
    pub minor: u8,
}

impl ShaderModel {
    /// Direct3D Shader Model 5.1（不支持 DXIL 6.0 离线包）。
    pub const SM_5_1: Self = Self { major: 5, minor: 1 };
    /// Direct3D Shader Model 6.0（DXIL 最低要求）。
    pub const SM_6_0: Self = Self { major: 6, minor: 0 };
    /// Direct3D Shader Model 6.6。
    pub const SM_6_6: Self = Self { major: 6, minor: 6 };

    /// 创建着色器模型版本。
    #[must_use]
    pub const fn new(major: u8, minor: u8) -> Self {
        Self { major, minor }
    }
}

/// DX12 硬件适配器双重门禁判定结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HardwareGateDecision {
    /// 同时满足 `ResourceBindingTier >= Tier2` 与 `ShaderModel >= SM_6_0`。
    Accepted,
    /// 资源绑定阶位低于 `Tier2`，须跳过该硬件并回退下一合格适配器或 WARP。
    RejectedBindingTier(ResourceBindingTier),
    /// 最高着色器模型低于 `SM_6_0`，须跳过该硬件并回退下一合格适配器或 WARP。
    RejectedShaderModel(ShaderModel),
}

/// 评估 DX12 硬件适配器是否满足双重硬件门禁（`ResourceBindingTier >= Tier2` 且 `SM >= 6.0`）。
#[must_use]
pub const fn evaluate_dx12_hardware_gate(
    binding_tier: ResourceBindingTier,
    highest_shader_model: ShaderModel,
) -> HardwareGateDecision {
    if (binding_tier as u8) < (ResourceBindingTier::Tier2 as u8) {
        return HardwareGateDecision::RejectedBindingTier(binding_tier);
    }
    if highest_shader_model.major < ShaderModel::SM_6_0.major {
        return HardwareGateDecision::RejectedShaderModel(highest_shader_model);
    }
    HardwareGateDecision::Accepted
}

/// 设备级只读硬件能力快照。
///
/// 子像素几何（`SubpixelLayout`）属于每窗口/每显示器的 `SurfaceConfig`，不置于此处。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendCapabilities {
    /// 支持的最大 2D 纹理单边像素尺寸。
    pub max_texture_dimension_2d: u32,
    /// 支持的最大 3D 纹理单边像素尺寸。
    pub max_texture_dimension_3d: u32,
    /// 动态 Uniform 缓冲偏移对齐字节数。
    pub min_uniform_buffer_offset_alignment: u32,
    /// 存储缓冲偏移对齐字节数。
    pub min_storage_buffer_offset_alignment: u32,
    /// 根常量 / immediate data 支持的最大字节数。
    pub max_root_constants_bytes: u32,
    /// `R16Float` 纹理是否支持硬件线性滤波（Spandrel 3D LUT 回退判据）。
    pub r16_float_linear_filtering: bool,
    /// 是否支持双源颜色混合（LCD 亚像素文本门禁）。
    pub dual_source_blending: bool,
    /// 是否支持计算着色器管线。
    pub compute_shaders: bool,
    /// 瞬态资源池是否启用底层 Placed-Heap 物理内存别名。
    pub placed_heap_aliasing: bool,
    /// 设备/交换链级支持的色彩空间呈现标志位集。
    pub color_space_support: ColorSpaceSupportFlags,
}

impl BackendCapabilities {
    /// 查询目标色彩空间是否受呈现能力标志支持。
    #[must_use]
    pub const fn supports_color_space_present(self, color_space: ColorSpace) -> bool {
        self.color_space_support.supports(color_space)
    }
}

/// 单调递增的非零设备代际编号；每次设备创建或丢失重建都获得新代际。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceEpoch(NonZeroU64);

impl DeviceEpoch {
    /// 从非零原始序号构造设备代际；零值返回 `None`。
    #[must_use]
    pub const fn new(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    /// 导出底层非零序号。
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// 设备丢失原因分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DeviceLossReason {
    /// 原因未知或驱动未提供细分码。
    Unknown,
    /// 设备被宿主主动销毁。
    Destroyed,
    /// 适配器物理拔出、热切或驱动升级移除。
    Removed,
    /// GPU 超时（TDR）或命令执行挂起。
    Hung,
    /// 驱动执行设备重置。
    Reset,
    /// 驱动内部错误。
    DriverInternalError,
}

/// 绑定设备代际的异步设备丢失事件，用于过滤迟到回调避免误触发新代际重建。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceLossEvent {
    /// 触发丢失回调的设备代际。
    pub epoch: DeviceEpoch,
    /// 丢失原因。
    pub reason: DeviceLossReason,
    /// 底层驱动或验证层诊断信息。
    pub message: String,
}

/// 后端无关归一化的交换链帧获取状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AcquireStatus {
    /// 成功获取后备缓冲且处于最优呈现态。
    Ok,
    /// 成功获取后备缓冲，但配置次优（可呈现并在后续机会重配）。
    Suboptimal,
    /// 本次获取超时；跳过呈现并保留未提交脏区。
    Timeout,
    /// 窗口被完全遮挡；跳过呈现并保留未提交脏区。
    Occluded,
    /// 交换链配置已过期，需按当前尺寸/格式重配后再试。
    Outdated,
    /// 底层设备已丢失，需按全窗口原子销毁序重建设备与表面。
    DeviceLost,
    /// 底层 API 验证失败。
    Validation,
}

/// `RenderSurface::acquire_next_frame` 的携带帧结果。
#[derive(Debug)]
pub enum AcquireOutcome<F> {
    /// 成功取得当前帧（最优态）。
    Ok(F),
    /// 成功取得当前帧（次优态）。
    Suboptimal(F),
    /// 超时，无帧返回。
    Timeout,
    /// 遮挡，无帧返回。
    Occluded,
    /// 表面配置已过期，无帧返回。
    Outdated,
    /// 设备已丢失，无帧返回。
    DeviceLost,
    /// 验证错误，无帧返回。
    Validation,
}

impl<F> AcquireOutcome<F> {
    /// 提取不含帧对象的状态枚举。
    #[must_use]
    pub const fn status(&self) -> AcquireStatus {
        match self {
            Self::Ok(_) => AcquireStatus::Ok,
            Self::Suboptimal(_) => AcquireStatus::Suboptimal,
            Self::Timeout => AcquireStatus::Timeout,
            Self::Occluded => AcquireStatus::Occluded,
            Self::Outdated => AcquireStatus::Outdated,
            Self::DeviceLost => AcquireStatus::DeviceLost,
            Self::Validation => AcquireStatus::Validation,
        }
    }

    /// 若本次获取产出了可绘制帧，则取出该帧。
    #[must_use]
    pub fn into_frame(self) -> Option<F> {
        match self {
            Self::Ok(frame) | Self::Suboptimal(frame) => Some(frame),
            Self::Timeout
            | Self::Occluded
            | Self::Outdated
            | Self::DeviceLost
            | Self::Validation => None,
        }
    }
}

/// GPU 抽象层显式错误；生产路径不使用 panic。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GpuError {
    /// 未找到满足门禁条件的可用适配器（含软件回退）。
    NoAdapter,
    /// 适配器拒绝创建设备。
    NoDevice {
        /// 底层错误描述。
        message: String,
    },
    /// 目标或资源不支持所请求的纹理格式。
    UnsupportedFormat {
        /// 被拒绝的纹理格式。
        format: TextureFormat,
    },
    /// 当前设备不支持所需特性或能力。
    UnsupportedFeature {
        /// 缺失能力描述。
        feature: String,
    },
    /// 描述符参数不合法（如零尺寸、越界采样器槽位或非法资源引用）。
    InvalidDescriptor {
        /// 违规原因描述。
        message: String,
    },
    /// 显存或上传环空间耗尽。
    OutOfMemory {
        /// 失败上下文。
        message: String,
    },
    /// 底层 GPU 设备已丢失。
    DeviceLost {
        /// 底层错误描述。
        message: String,
    },
    /// 后端验证层或驱动报告契约违规。
    Validation {
        /// 违规详情。
        message: String,
    },
    /// 纹理同步读回失败。
    ReadbackFailed {
        /// 失败详情。
        message: String,
    },
    /// 外部纹理句柄已过期、适配器不匹配或处于失效状态。
    ExternalSurfaceInvalid {
        /// 失效详情。
        message: String,
    },
    /// 离线着色器包完整性或容器校验失败。
    ShaderBundleInvalid {
        /// 失败详情。
        message: String,
    },
    /// 有界围栏等待发生内部错误。
    FenceFailed {
        /// 失败详情。
        message: String,
    },
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter => f.write_str("no usable GPU adapter"),
            Self::NoDevice { message } => write!(f, "GPU device creation failed: {message}"),
            Self::UnsupportedFormat { format } => {
                write!(f, "unsupported GPU texture format {format:?}")
            }
            Self::UnsupportedFeature { feature } => {
                write!(f, "unsupported GPU feature: {feature}")
            }
            Self::InvalidDescriptor { message } => {
                write!(f, "invalid GPU resource descriptor: {message}")
            }
            Self::OutOfMemory { message } => write!(f, "GPU out of memory: {message}"),
            Self::DeviceLost { message } => write!(f, "GPU device lost: {message}"),
            Self::Validation { message } => write!(f, "GPU validation error: {message}"),
            Self::ReadbackFailed { message } => write!(f, "GPU readback failed: {message}"),
            Self::ExternalSurfaceInvalid { message } => {
                write!(f, "external surface lease invalid: {message}")
            }
            Self::ShaderBundleInvalid { message } => {
                write!(f, "shader bundle validation failed: {message}")
            }
            Self::FenceFailed { message } => write!(f, "GPU fence wait failed: {message}"),
        }
    }
}

impl Error for GpuError {}
