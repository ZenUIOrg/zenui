//! 顶层安全 GPU 后端契约：[`RenderBackend`]、[`RenderDevice`] 与 [`RenderSurface`]。

use crate::adapter::{
    AcquireOutcome, BackendCapabilities, DeviceEpoch, DeviceRequest, GpuAdapterInfo, GpuError,
};
use crate::command::{
    CommandRecorder, PresentParams, TextureCopyOrigin, TextureDataLayout, UploadRingSlice,
};
use crate::external::ExternalTextureDesc;
use crate::format::{
    BufferUsages, ColorSpace, Extent3d, SamplerDescriptor, SurfaceConfig, TextureDimension,
    TextureFormat, TextureUsages,
};
use crate::handle::{
    BindGroupId, BindSlotLayoutId, BufferId, ComputePipelineId, ExternalTextureHandle,
    RenderPipelineId, SamplerId, TextureId, TextureViewId,
};
use crate::pipeline::{
    BindSlotEntry, ComputePipelineDescriptor, RenderPipelineDescriptor, StaticBindLayoutDescriptor,
};
use crate::transient::{TransientPoolStats, TransientResourceRole};

/// 缓冲区创建描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// 字节容量（必须非零）。
    pub size: u64,
    /// 用途标志位。
    pub usage: BufferUsages,
}

/// 纹理创建描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// 纹理尺寸（各维度必须非零）。
    pub size: Extent3d,
    /// Mip 层级数（通常为 `1`）。
    pub mip_level_count: u32,
    /// 多重采样数（通常为 `1`）。
    pub sample_count: u32,
    /// 2D 或 3D 维度。
    pub dimension: TextureDimension,
    /// 纹素格式。
    pub format: TextureFormat,
    /// 用途标志位。
    pub usage: TextureUsages,
}

impl<'a> TextureDescriptor<'a> {
    /// 构造单层非多重采样 2D 纹理描述。
    #[must_use]
    pub const fn d2(
        label: Option<&'a str>,
        width: u32,
        height: u32,
        format: TextureFormat,
        usage: TextureUsages,
    ) -> Self {
        Self {
            label,
            size: Extent3d::d2(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage,
        }
    }
}

/// 纹理视图创建描述。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureViewDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// 视图维度覆盖（`None` 继承纹理维度）。
    pub dimension: Option<TextureDimension>,
    /// 视图格式覆盖（`None` 继承纹理格式）。
    pub format: Option<TextureFormat>,
    /// 视图起始 mip 层级（默认为 `0`）。
    pub base_mip_level: u32,
    /// 视图覆盖的 mip 层级数（`None` 表示从 `base_mip_level` 到纹理末级）。
    pub mip_level_count: Option<u32>,
}

/// 静态槽位绑定组创建描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BindGroupDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// 所属静态槽位布局句柄。
    pub layout: BindSlotLayoutId,
    /// 组内资源绑定项切片。
    pub entries: &'a [BindSlotEntry],
}

/// GPU 纹理同步读回结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadbackPixels {
    /// 按 `bytes_per_row` 行对齐的原始像素字节。
    pub bytes: Vec<u8>,
    /// 每行对齐后的字节跨度。
    pub bytes_per_row: u32,
    /// 读回宽度（像素）。
    pub width: u32,
    /// 读回高度（像素）。
    pub height: u32,
    /// 纹理像素格式。
    pub format: TextureFormat,
}

impl ReadbackPixels {
    /// 读取指定像素坐标 `(x, y)` 的 4 字节原始通道数据（用于 4 字节每像素格式）。
    #[must_use]
    pub fn pixel_4(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height || self.format.bytes_per_pixel() != 4 {
            return None;
        }
        let start = (y as usize)
            .checked_mul(self.bytes_per_row as usize)?
            .checked_add((x as usize).checked_mul(4)?)?;
        let end = start.checked_add(4)?;
        let slice = self.bytes.get(start..end)?;
        Some([slice[0], slice[1], slice[2], slice[3]])
    }
}

/// 后端句柄表当前存活资源计数（用于泄漏回归与释放验证）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LiveResourceCounts {
    /// 存活缓冲区数。
    pub buffers: usize,
    /// 存活纹理数。
    pub textures: usize,
    /// 存活纹理视图数。
    pub texture_views: usize,
    /// 存活采样器数。
    pub samplers: usize,
    /// 存活绑定组布局数。
    pub bind_slot_layouts: usize,
    /// 存活绑定组数。
    pub bind_groups: usize,
    /// 存活渲染管线数。
    pub render_pipelines: usize,
    /// 存活计算管线数。
    pub compute_pipelines: usize,
    /// 存活外部纹理注册数。
    pub external_textures: usize,
}

impl LiveResourceCounts {
    /// 全部计数均为零的常量基线。
    pub const ZERO: Self = Self {
        buffers: 0,
        textures: 0,
        texture_views: 0,
        samplers: 0,
        bind_slot_layouts: 0,
        bind_groups: 0,
        render_pipelines: 0,
        compute_pipelines: 0,
        external_textures: 0,
    };
}

/// 每 `Host` 共享 1 份的安全 GPU 设备契约。
///
/// 持有图集、PSO 缓存、上传环与瞬态资源池；具体后端以内部可变性支持在活跃命令录制器
/// 存活期间惰性创建管线与缓冲区。
pub trait RenderDevice {
    /// 已完成录制、等待提交的命令缓冲类型。
    type CommandBuffer;
    /// 与本设备配套的命令录制器类型。
    type Recorder: CommandRecorder;

    /// 当前设备单调递增的唯一纪元。
    fn epoch(&self) -> DeviceEpoch;

    /// 当前设备使用的适配器诊断信息。
    fn adapter_info(&self) -> &GpuAdapterInfo;

    /// 当前设备的只读硬件能力快照。
    fn capabilities(&self) -> &BackendCapabilities;

    /// 创建缓冲区。
    fn create_buffer(&self, desc: &BufferDescriptor<'_>) -> Result<BufferId, GpuError>;

    /// 销毁缓冲区并立即回收底层对象。
    fn destroy_buffer(&self, id: BufferId);

    /// 向缓冲区指定偏移写入 CPU 字节切片。
    fn write_buffer(&self, buffer: BufferId, offset: u64, data: &[u8]) -> Result<(), GpuError>;

    /// 从设备持久上传环申请并写入一段对齐切片（供录制前定容单调上传使用）。
    fn stage_upload_slice(&self, alignment: u64, data: &[u8]) -> Result<UploadRingSlice, GpuError>;

    /// 重置帧内持久上传环游标（帧尾提交完成后调用）。
    fn reset_upload_ring(&self);

    /// 创建纹理。
    fn create_texture(&self, desc: &TextureDescriptor<'_>) -> Result<TextureId, GpuError>;

    /// 为已有纹理创建视图。
    fn create_texture_view(
        &self,
        texture: TextureId,
        desc: &TextureViewDescriptor<'_>,
    ) -> Result<TextureViewId, GpuError>;

    /// 销毁纹理对象。
    fn destroy_texture(&self, id: TextureId);

    /// 销毁纹理视图对象。
    fn destroy_texture_view(&self, id: TextureViewId);

    /// 查询指定纹理视图起始 mip 层级的 `(format, width, height)`；句柄无效或已销毁时返回 `None`。
    fn texture_view_info(&self, view: TextureViewId) -> Option<(TextureFormat, u32, u32)>;

    /// 查询指定纹理视图覆盖的 mip 层级数；句柄无效或已销毁时返回 `None`。
    fn texture_view_mip_levels(&self, view: TextureViewId) -> Option<u32>;

    /// 将 CPU 纹理像素写入目标纹理子区域。
    fn write_texture_region(
        &self,
        dst: TextureCopyOrigin,
        data: &[u8],
        layout: TextureDataLayout,
        extent: Extent3d,
    ) -> Result<(), GpuError>;

    /// 创建非比较采样器。
    fn create_sampler(&self, desc: &SamplerDescriptor<'_>) -> Result<SamplerId, GpuError>;

    /// 销毁采样器。
    fn destroy_sampler(&self, id: SamplerId);

    /// 创建静态绑定槽位布局。
    fn create_bind_slot_layout(
        &self,
        desc: &StaticBindLayoutDescriptor<'_>,
    ) -> Result<BindSlotLayoutId, GpuError>;

    /// 销毁静态绑定槽位布局。
    fn destroy_bind_slot_layout(&self, id: BindSlotLayoutId);

    /// 创建静态绑定组。
    fn create_bind_group(&self, desc: &BindGroupDescriptor<'_>) -> Result<BindGroupId, GpuError>;

    /// 销毁静态绑定组。
    fn destroy_bind_group(&self, id: BindGroupId);

    /// 创建图形渲染管线（PSO）。
    fn create_render_pipeline(
        &self,
        desc: &RenderPipelineDescriptor<'_>,
    ) -> Result<RenderPipelineId, GpuError>;

    /// 销毁图形渲染管线。
    fn destroy_render_pipeline(&self, id: RenderPipelineId);

    /// 创建计算管线（PSO）。
    fn create_compute_pipeline(
        &self,
        desc: &ComputePipelineDescriptor<'_>,
    ) -> Result<ComputePipelineId, GpuError>;

    /// 销毁计算管线。
    fn destroy_compute_pipeline(&self, id: ComputePipelineId);

    /// 从瞬态池获取或创建离屏中间纹理与视图（交换链与 `PersistentTarget` 不得经由此接口）。
    fn acquire_transient_texture(
        &self,
        role: TransientResourceRole,
        desc: &TextureDescriptor<'_>,
    ) -> Result<(TextureId, TextureViewId), GpuError>;

    /// 归还或释放瞬态纹理与配套视图。
    fn release_transient_texture(&self, texture: TextureId, view: TextureViewId);

    /// 返回当前瞬态池观测计数。
    fn transient_pool_stats(&self) -> TransientPoolStats;

    /// 登记外部纹理并返回绑定当前设备纪元的代际安全句柄。
    fn register_external_texture(
        &self,
        desc: ExternalTextureDesc,
    ) -> Result<ExternalTextureHandle, GpuError>;

    /// 注销外部纹理句柄。
    fn unregister_external_texture(&self, handle: ExternalTextureHandle);

    /// 检查外部纹理句柄是否仍属于当前设备纪元且处于有效状态。
    fn is_external_texture_valid(&self, handle: ExternalTextureHandle) -> bool;

    /// 创建新的命令录制器。
    fn create_command_recorder(&self, label: Option<&str>) -> Self::Recorder;

    /// 结束命令录制并产出可提交的命令缓冲。
    fn finish_recorder(&self, recorder: Self::Recorder) -> Self::CommandBuffer;

    /// 提交单个已录制命令缓冲至主图形队列。
    fn submit(&self, command_buffer: Self::CommandBuffer) -> Result<(), GpuError>;

    /// 将纹理子区域同步拷回 CPU 内存（承接离屏像素回归与黄金对比）。
    fn readback_texture(
        &self,
        texture: TextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, GpuError>;

    /// 将缓冲区区间同步拷回 CPU 内存（承接计算着色器输出验证与回读）。
    ///
    /// 目标缓冲区必须具备 [`BufferUsages::COPY_SRC`]，且 `offset` 与 `size` 须 4 字节对齐且不越界。
    fn readback_buffer(
        &self,
        buffer: BufferId,
        offset: u64,
        size: u64,
    ) -> Result<Vec<u8>, GpuError> {
        let _ = (buffer, offset, size);
        Err(GpuError::UnsupportedFeature {
            feature: String::from("readback_buffer"),
        })
    }

    /// 发射围栏并在 `timeout_ms` 毫秒上限内等待 GPU 完成（`true` 表示已到达，`false` 表示超时）。
    fn signal_and_wait_fence(&self, timeout_ms: u32) -> Result<bool, GpuError>;

    /// 在 `timeout_ms` 毫秒上限内等待已提交的队列围栏达到 `target`（供跨队列 `SurfaceLease` 同步使用）。
    ///
    /// 默认实现保持安全闭环：未显式实现围栏值观测的后端绝不误报就绪，对非零目标值返回 [`GpuError::FenceFailed`]。
    fn wait_fence(&self, target: u64, _timeout_ms: u32) -> Result<bool, GpuError> {
        if target == 0 {
            return Ok(true);
        }
        Err(GpuError::FenceFailed {
            message: String::from("backend does not support fence value waits"),
        })
    }

    /// 返回当前设备绑定的硬件适配器 LUID（若后端暴露），供 `SurfaceLease` 同适配器校验使用。
    fn adapter_luid(&self) -> Option<u64> {
        None
    }

    /// 查询当前句柄表存活资源计数（用于诊断与零泄漏断言）。
    fn live_resource_counts(&self) -> LiveResourceCounts;
}

/// 每窗口 1 份的安全呈现表面契约。
pub trait RenderSurface<D: RenderDevice> {
    /// 获取到的单帧后备缓冲句柄类型。
    type Frame;

    /// 当前已生效的表面配置。
    fn config(&self) -> &SurfaceConfig;

    /// 按新配置重配交换链表面。
    fn configure(&mut self, device: &D, config: SurfaceConfig) -> Result<(), GpuError>;

    /// 获取下一张可绘制后备缓冲，返回归一化的 [`AcquireOutcome`]。
    fn acquire_next_frame(&mut self) -> AcquireOutcome<Self::Frame>;

    /// 取出已获取帧对应的纹理与视图句柄。
    fn frame_handles(&self, frame: &Self::Frame) -> (TextureId, TextureViewId);

    /// 提交并呈现该帧（支持 `PresentParams::dirty_rects` 与 `sync_interval`）。
    fn present(&mut self, frame: Self::Frame, params: PresentParams<'_>) -> Result<(), GpuError>;

    /// 查询该表面所在输出是否支持指定色彩空间直接呈现。
    fn supports_color_space(&self, color_space: ColorSpace) -> bool;
}

/// 顶层安全 GPU 后端入口（过渡 `wgpu` 适配器及原生 `zenui-dx12`/`zenui-metal`/`zenui-vulkan` 均实现本 trait）。
pub trait RenderBackend {
    /// 该后端产出的设备实现类型。
    type Device: RenderDevice;

    /// 后端稳定标识名（如 `"wgpu"`、`"dx12"`、`"metal"`、`"vulkan"`）。
    fn name(&self) -> &'static str;

    /// 创建无头 GPU 设备（支持一等 WARP/软件回退与双重硬件门禁）。
    fn create_headless_device(&self, request: &DeviceRequest) -> Result<Self::Device, GpuError>;
}
