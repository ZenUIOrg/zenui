//! 静态槽位绑定 ABI、采样器堆表、只读存储缓冲、AOT 显式映射与管线描述。

use std::ops::{BitOr, BitOrAssign};

use crate::adapter::GpuError;
use crate::format::{BlendMode, ColorWrites, DepthStencilState, SamplerDescriptor, TextureFormat};
use crate::handle::{BindSlotLayoutId, BufferId, SamplerId, TextureViewId};

/// Naga HLSL 采样器堆容量（要求 D3D12 `ResourceBindingTier >= Tier2`）。
pub const NAGA_SAMPLER_HEAP_CAPACITY: u32 = 2_048;

/// HLSL 采样器索引结构化缓冲（`nagaGroup{G}SamplerIndexArray`）专用寄存器空间 `space8`。
pub const HLSL_SAMPLER_INDEX_BUFFER_SPACE: u8 = 8;

/// HLSL 全局非比较采样器堆保留槽位：`ClampToEdge` + `Nearest`。
pub const SAMPLER_HEAP_SLOT_NEAREST_CLAMP: u32 = 0;

/// HLSL 全局非比较采样器堆保留槽位：`ClampToEdge` + `Linear`。
pub const SAMPLER_HEAP_SLOT_LINEAR_CLAMP: u32 = 1;

/// HLSL 全局非比较采样器堆保留槽位：`ClampToEdge` + `Linear`/`Linear`/`Linear` 三线性过滤。
pub const SAMPLER_HEAP_SLOT_TRILINEAR_CLAMP: u32 = 2;

/// MSL 顶点/实例缓冲槽位起始编号（`0..20` 专供 Uniform/Storage 缓冲，`20..30` 专供顶点缓冲）。
pub const RESERVED_MSL_VERTEX_BUFFER_BASE: u32 = 20;

/// MSL 动态数组 `_buffer_sizes` 保留槽位，全局排除于普通缓冲槽分配器之外。
pub const RESERVED_MSL_SIZES_BUFFER_SLOT: u32 = 30;

/// 着色器阶段可见性位标志。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ShaderStageFlags(u8);

impl ShaderStageFlags {
    /// 顶点阶段。
    pub const VERTEX: Self = Self(1 << 0);
    /// 片元阶段。
    pub const FRAGMENT: Self = Self(1 << 1);
    /// 计算阶段。
    pub const COMPUTE: Self = Self(1 << 2);
    /// 顶点与片元阶段。
    pub const VERTEX_FRAGMENT: Self = Self((1 << 0) | (1 << 1));

    /// 是否包含给定阶段标志。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

impl BitOr for ShaderStageFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for ShaderStageFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// 静态绑定槽位种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BindingSlotKind {
    /// Uniform 常量缓冲（支持静态或动态偏移）。
    UniformBuffer {
        /// 是否启用每绘制动态偏移。
        dynamic_offset: bool,
        /// 最小可见窗口字节数（0 表示无下限校验）。
        min_size: u64,
    },
    /// 只读存储缓冲（HLSL 下沉为 `ByteAddressBuffer` RAW SRV；三后端禁用 `arrayLength()`）。
    ReadOnlyStorageBuffer {
        /// 最小可见窗口字节数。
        min_size: u64,
    },
    /// 可读写存储缓冲（HLSL 下沉为 `RWByteAddressBuffer` RAW UAV；供计算剔除等无 `arrayLength()` 管线）。
    StorageBuffer {
        /// 最小可见窗口字节数。
        min_size: u64,
    },
    /// 2D 采样浮点纹理。
    Texture2d {
        /// 是否允许硬件双线性过滤。
        filterable: bool,
    },
    /// 3D 采样浮点纹理（如 Spandrel 3D LUT）。
    Texture3d {
        /// 是否允许硬件三线性过滤。
        filterable: bool,
    },
    /// 非比较过滤采样器。
    Sampler,
}

/// 单个静态绑定槽位声明。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StaticBindSlotEntry {
    /// 组内绑定编号（对应 WGSL `@binding(n)`）。
    pub binding: u32,
    /// 可见着色器阶段。
    pub visibility: ShaderStageFlags,
    /// 槽位资源类型。
    pub kind: BindingSlotKind,
}

/// 一组静态绑定槽位的布局描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticBindLayoutDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// 该组内的槽位条目列表。
    pub entries: &'a [StaticBindSlotEntry],
}

/// 绑定至单个静态槽位的具体资源。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BindSlotResource {
    /// 缓冲区切片绑定。
    Buffer {
        /// 缓冲区句柄。
        buffer: BufferId,
        /// 字节偏移。
        offset: u64,
        /// 可选窗口大小（`None` 表示绑定至缓冲末尾）。
        size: Option<u64>,
    },
    /// 纹理视图绑定。
    TextureView(TextureViewId),
    /// 采样器绑定。
    Sampler(SamplerId),
}

/// 创建静态绑定组时的单条资源项。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BindSlotEntry {
    /// 对应布局中的 `@binding(n)`。
    pub binding: u32,
    /// 绑定的资源。
    pub resource: BindSlotResource,
}

/// 预填充 2048 槽全局非比较采样器堆中的单槽配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SamplerHeapSlot<'a> {
    /// 全局采样器堆槽位下标（必须严格小于 [`NAGA_SAMPLER_HEAP_CAPACITY`]）。
    pub slot: u32,
    /// 该槽对应的非比较采样器描述。
    pub descriptor: SamplerDescriptor<'a>,
}

impl<'a> SamplerHeapSlot<'a> {
    /// 校验槽位下标合法并构造条目。
    pub fn new(slot: u32, descriptor: SamplerDescriptor<'a>) -> Result<Self, GpuError> {
        if slot >= NAGA_SAMPLER_HEAP_CAPACITY {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "sampler heap slot {slot} exceeds capacity {NAGA_SAMPLER_HEAP_CAPACITY}"
                ),
            });
        }
        Ok(Self { slot, descriptor })
    }
}

/// 着色器目标后端格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderBackendTarget {
    /// 过渡期运行期 WGSL 源码。
    WgslSource,
    /// Windows 离线 DXIL SM 6.0 字节码。
    DxilSm60,
    /// Apple Metal 着色语言或预编译 metallib。
    Msl,
    /// Vulkan SPIR-V 字节码。
    SpirV,
}

/// 离线着色器制品形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderArtifactKind {
    /// WGSL 源码文本。
    Wgsl,
    /// DXBC 容器包装的 DXIL 字节码。
    Dxil,
    /// MSL 源码文本（入库并由 macOS CI 编成 metallib）。
    MslSource,
    /// 预编译 Apple metallib 二进制。
    Metallib,
    /// SPIR-V 二进制字流。
    SpirV,
}

/// 离线 AOT 多后端着色器载荷（由 `xtask build-shaders` 生成，各原生后端按目标平台按需嵌入，零跨平台体积膨胀）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AotShaderPayload<'a> {
    /// 着色器在离线清单中的逻辑名称。
    pub name: &'a str,
    /// Windows DX12 顶点阶段 DXIL SM 6.0 字节码。
    pub dxil_vs: Option<&'a [u8]>,
    /// Windows DX12 顶点阶段 DXIL 预计算 SHA-256（供 DX12 PSO 缓存键免运行期全量哈希）。
    pub dxil_vs_sha256: Option<[u8; 32]>,
    /// Windows DX12 片元阶段 DXIL SM 6.0 字节码（纯深度管线为 `None`）。
    pub dxil_ps: Option<&'a [u8]>,
    /// Windows DX12 片元阶段 DXIL 预计算 SHA-256。
    pub dxil_ps_sha256: Option<[u8; 32]>,
    /// Windows DX12 计算阶段 DXIL SM 6.0 字节码。
    pub dxil_cs: Option<&'a [u8]>,
    /// Windows DX12 计算阶段 DXIL 预计算 SHA-256。
    pub dxil_cs_sha256: Option<[u8; 32]>,
    /// Apple Metal 离线 MSL 源码（`lang_version >= 1.2`）。
    pub msl: Option<&'a str>,
    /// Vulkan 离线 SPIR-V 字节流（小端 4 字节对齐）。
    pub spirv: Option<&'a [u8]>,
    /// 过渡期 `wgpu` 后端消费的源 WGSL（Windows 原生 DX12 切换后不再嵌入）。
    pub wgsl: Option<&'a str>,
}

/// 传给后端创建管线的着色器载荷。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderSourcePayload<'a> {
    /// WGSL 源码（过渡 `wgpu` 后端消费）。
    Wgsl(&'a str),
    /// 离线编译并通过完整性校验的单个阶段 DXIL 二进制（如计算着色器）。
    Dxil(&'a [u8]),
    /// 离线编译并通过完整性校验的图形阶段 DXIL 对（顶点 + 可选片元）。
    DxilGraphics {
        /// 顶点阶段 DXIL SM 6.0 字节码。
        vertex: &'a [u8],
        /// 片元阶段 DXIL SM 6.0 字节码（纯深度预通可为 `None`）。
        fragment: Option<&'a [u8]>,
    },
    /// MSL 源码。
    Msl(&'a str),
    /// 预编译 metallib。
    Metallib(&'a [u8]),
    /// SPIR-V 32-bit 指令字流。
    SpirV(&'a [u32]),
    /// 离线多后端 AOT 着色器包。
    Aot(AotShaderPayload<'a>),
}

/// 着色器模块与入口描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderModuleDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// 着色器源码或离线字节码载荷。
    pub source: ShaderSourcePayload<'a>,
    /// 顶点入口函数名（计算管线为 `None`）。
    pub vertex_entry: Option<&'a str>,
    /// 片元入口函数名（纯深度或计算管线可为 `None`）。
    pub fragment_entry: Option<&'a str>,
    /// 计算入口函数名（图形管线为 `None`）。
    pub compute_entry: Option<&'a str>,
    /// 可选离线包 SHA-256 摘要，用于 PSO 缓存键与完整性校验。
    pub sha256: Option<[u8; 32]>,
}

/// HLSL 单条 `(group, binding) -> (space, register)` 显式绑定映射。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HlslBindingTarget {
    /// WGSL `@group`。
    pub group: u32,
    /// WGSL `@binding`。
    pub binding: u32,
    /// HLSL `space`。
    pub space: u8,
    /// HLSL `register` 编号（采样器组下为索引数组下标）。
    pub register: u32,
}

/// HLSL 采样器组索引缓冲与全局采样器堆槽映射。
///
/// 离线 HLSL 将采样器 `BindTarget.register` 直接设为 `heap_slot`，使生成代码访问
/// `nagaSamplerHeap[nagaGroup{G}SamplerIndexArray[heap_slot]]`；`zenui-dx12` 在 `space8`
/// 共享单份设备期 2048×`u32` 恒等表（`index_array[i] = i`）即可零每帧分配完成解析。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HlslSamplerBindingTarget {
    /// 含采样器的 WGSL `@group`。
    pub group: u32,
    /// 该采样器在组内的 WGSL `@binding`。
    pub binding: u32,
    /// 索引结构化缓冲 `nagaGroup{G}SamplerIndexArray` 的 `space`。
    pub index_buffer_space: u8,
    /// 索引结构化缓冲的 SRV 寄存器 `tN`。
    pub index_buffer_register: u32,
    /// 该组内各采样器在 `nagaSamplerHeap[2048]` 中的全局槽位下标。
    pub heap_slot: u32,
}

/// HLSL SM 6.0 离线 AOT 显式映射清单（`fake_missing_bindings: false`、`restrict_indexing: false`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HlslAotBindingMap {
    /// 普通缓冲与纹理资源绑定表。
    pub bindings: Vec<HlslBindingTarget>,
    /// 采样器索引缓冲与堆槽映射表（禁止比较采样器）。
    pub samplers: Vec<HlslSamplerBindingTarget>,
    /// 可选根常量目标 `(space, register)`。
    pub immediates_target: Option<(u8, u32)>,
}

/// MSL 单条 `(group, binding)` 到 Metal 缓冲/纹理/采样器槽的显式映射。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MslBindingTarget {
    /// WGSL `@group`。
    pub group: u32,
    /// WGSL `@binding`。
    pub binding: u32,
    /// Metal `buffer(n)` 槽（若为缓冲）。
    pub buffer_slot: Option<u8>,
    /// Metal `texture(n)` 槽（若为纹理）。
    pub texture_slot: Option<u8>,
    /// Metal `sampler(n)` 槽（若为采样器）。
    pub sampler_slot: Option<u8>,
}

/// MSL 单入口显式绑定清单（`lang_version >= (1, 2)`、`fake_missing_bindings: false`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MslAotEntryPointMap {
    /// 入口函数名。
    pub entry_point: String,
    /// 该入口全部已用资源映射（严禁与 `sizes_buffer_slot` 冲突）。
    pub resources: Vec<MslBindingTarget>,
    /// 使用动态长度存储数组时保留的 `_buffer_sizes` 槽位（默认 [`RESERVED_MSL_SIZES_BUFFER_SLOT`]）。
    pub sizes_buffer_slot: Option<u8>,
    /// 设备期只读哑 `_buffer_sizes` 缓冲最小字节数（`>= 4 * needs_host_buffer_byte_size_count`）。
    pub dummy_sizes_buffer_min_bytes: u32,
    /// 可选根常量缓冲槽。
    pub immediates_buffer_slot: Option<u8>,
}

impl MslAotEntryPointMap {
    /// 校验所有普通缓冲槽位未落入顶点/保留槽区间（`>= RESERVED_MSL_VERTEX_BUFFER_BASE`）且未与 `_buffer_sizes` 槽位冲突。
    pub fn validate(&self) -> Result<(), GpuError> {
        for res in &self.resources {
            if let Some(buf_slot) = res.buffer_slot
                && u32::from(buf_slot) >= RESERVED_MSL_VERTEX_BUFFER_BASE
            {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "MSL entry `{}` binding ({}, {}) buffer slot {buf_slot} collides with reserved vertex/sizes range (>={RESERVED_MSL_VERTEX_BUFFER_BASE})",
                        self.entry_point, res.group, res.binding
                    ),
                });
            }
        }
        if let Some(sizes_slot) = self.sizes_buffer_slot {
            for res in &self.resources {
                if res.buffer_slot == Some(sizes_slot) {
                    return Err(GpuError::InvalidDescriptor {
                        message: format!(
                            "MSL entry `{}` binding ({}, {}) collides with reserved sizes_buffer slot {sizes_slot}",
                            self.entry_point, res.group, res.binding
                        ),
                    });
                }
            }
            if self.immediates_buffer_slot == Some(sizes_slot) {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "MSL entry `{}` immediates_buffer collides with reserved sizes_buffer slot {sizes_slot}",
                        self.entry_point
                    ),
                });
            }
        }
        Ok(())
    }
}

/// SPIR-V 恒等 `(group, binding) -> (descriptor_set, binding)` 显式映射项。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SpirvBindingTarget {
    /// WGSL `@group` 与目标 `descriptor_set`。
    pub group: u32,
    /// WGSL `@binding` 与目标 `binding`。
    pub binding: u32,
}

/// SPIR-V 离线 AOT 显式映射清单（`fake_missing_bindings: false`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpirvAotBindingMap {
    /// 全量显式恒等绑定表。
    pub bindings: Vec<SpirvBindingTarget>,
}

/// 单个着色器在三后端上的完整离线 AOT 显式映射清单。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AotBindingManifest {
    /// HLSL SM 6.0 映射。
    pub hlsl: HlslAotBindingMap,
    /// MSL 逐入口映射。
    pub msl_entries: Vec<MslAotEntryPointMap>,
    /// SPIR-V 恒等映射。
    pub spirv: SpirvAotBindingMap,
}

impl AotBindingManifest {
    /// 校验三后端映射表的不变式（采样器堆上界与 MSL `_buffer_sizes` 槽位隔离）。
    pub fn validate(&self) -> Result<(), GpuError> {
        for s in &self.hlsl.samplers {
            if s.heap_slot >= NAGA_SAMPLER_HEAP_CAPACITY {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "HLSL sampler heap slot {} exceeds capacity {NAGA_SAMPLER_HEAP_CAPACITY}",
                        s.heap_slot
                    ),
                });
            }
        }
        for entry in &self.msl_entries {
            entry.validate()?;
        }
        Ok(())
    }
}

/// 顶点/实例属性元素格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VertexFormat {
    /// 2 个 `f32`。
    Float32x2,
    /// 3 个 `f32`。
    Float32x3,
    /// 4 个 `f32`。
    Float32x4,
    /// 1 个 `u32`。
    Uint32,
    /// 2 个 `u32`。
    Uint32x2,
    /// 4 个 `u32`。
    Uint32x4,
    /// 4 个归一化 `u8`。
    Unorm8x4,
}

impl VertexFormat {
    /// 返回单个属性元素的字节宽度。
    #[must_use]
    pub const fn byte_size(self) -> u64 {
        match self {
            Self::Uint32 | Self::Unorm8x4 => 4,
            Self::Float32x2 | Self::Uint32x2 => 8,
            Self::Float32x3 => 12,
            Self::Float32x4 | Self::Uint32x4 => 16,
        }
    }
}

/// 顶点缓冲步进模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VertexStepMode {
    /// 逐顶点步进。
    Vertex,
    /// 逐实例步进。
    Instance,
}

/// 单个顶点/实例属性定义。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VertexAttribute {
    /// 属性格式。
    pub format: VertexFormat,
    /// 在单个元素步幅内的字节偏移。
    pub offset: u64,
    /// 着色器 `@location(n)`。
    pub shader_location: u32,
}

/// 单个顶点/实例缓冲槽位布局。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VertexBufferLayout<'a> {
    /// 元素步幅（字节）。
    pub array_stride: u64,
    /// 逐顶点或逐实例步进。
    pub step_mode: VertexStepMode,
    /// 该缓冲提供的属性数组。
    pub attributes: &'a [VertexAttribute],
}

/// 图元装配拓扑。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PrimitiveTopology {
    /// 独立三角形列表。
    #[default]
    TriangleList,
    /// 三角形带（常用于全屏/实例四边形 4 顶点绘制）。
    TriangleStrip,
}

/// 渲染管线单个颜色目标输出状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColorTargetState {
    /// 目标纹理格式。
    pub format: TextureFormat,
    /// 混合模式。
    pub blend: BlendMode,
    /// 颜色通道写入掩码。
    pub write_mask: ColorWrites,
}

/// 图形渲染管线创建描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderPipelineDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// 按 group 顺序排列的静态绑定布局列表。
    pub bind_slot_layouts: &'a [BindSlotLayoutId],
    /// 根常量 / immediate data 字节数（须为 4 的倍数）。
    pub root_constants_bytes: u32,
    /// 着色器载荷与入口名。
    pub shader: ShaderModuleDescriptor<'a>,
    /// 顶点/实例缓冲布局列表。
    pub vertex_buffers: &'a [VertexBufferLayout<'a>],
    /// 图元拓扑。
    pub topology: PrimitiveTopology,
    /// 颜色输出目标状态（空切片表示纯深度预通）。
    pub color_targets: &'a [ColorTargetState],
    /// 可选深度模板状态。
    pub depth_stencil: Option<DepthStencilState>,
}

/// 计算管线创建描述（预留供大规模矢量与画布计算通道使用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComputePipelineDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// 按 group 顺序排列的静态绑定布局列表。
    pub bind_slot_layouts: &'a [BindSlotLayoutId],
    /// 根常量字节数。
    pub root_constants_bytes: u32,
    /// 计算着色器载荷与入口名。
    pub shader: ShaderModuleDescriptor<'a>,
}
