//! `Dx12Backend` 与 `Dx12Device`：完整实现 `zenui-gpu` 的 `RenderBackend` 与 `RenderDevice`。
//!
//! 关键不变量：
//! - 严格四层锁序：`queue_submit_lock` -> `upload_ring` -> `pending_uploads` -> `state`；
//! - `destroy_*` 立即从活跃句柄表摘除（保证 `live_resource_counts()` 即时归零），底层 COM 对象与
//!   描述符区间经由围栏延迟回收队列在 GPU 执行完成后安全释放；
//! - `write_buffer` / `write_texture_region` 零 GPU 停顿批量暂存至 `pending_uploads`，于下次
//!   `submit` / `readback_texture` / `signal_and_wait_fence` 前与状态修补列表合并提交；
//! - 全部图形/计算 PSO 创建前强制通过 `zenui_gpu::validate_dxbc_container` 校验，明令拒收
//!   `BYPASS`/`PREVIEW_BYPASS` 与受损校验和，并在非 WARP 适配器上可选启用 `ID3D12PipelineLibrary1` 磁盘缓存。

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_COMMAND_QUEUE_FLAG_NONE,
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DEPTH_STENCIL_VIEW_DESC,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
    D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DSV_DIMENSION_TEXTURE2D, D3D12_DSV_FLAG_NONE,
    D3D12_FENCE_FLAG_NONE, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK,
    D3D12_HEAP_TYPE_UPLOAD, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RENDER_TARGET_VIEW_DESC,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_RESOURCE_STATES, D3D12_RTV_DIMENSION_TEXTURE2D, D3D12_TEX2D_DSV, D3D12_TEX2D_RTV,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandAllocator, ID3D12CommandQueue, ID3D12Device,
    ID3D12Fence, ID3D12PipelineState, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIFactory4;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use zenui_gpu::{
    BackendCapabilities, BindGroupDescriptor, BindGroupId, BindSlotLayoutId, BufferDescriptor,
    BufferId, BufferUsages, ComputePipelineDescriptor, ComputePipelineId, DeviceEpoch,
    DeviceLossEvent, DeviceRequest, Extent3d, ExternalTextureDesc, ExternalTextureHandle,
    GpuAdapterInfo, GpuError, LiveResourceCounts, Origin3d, PsoCacheKey, PsoCachePolicy,
    ReadbackPixels, RenderBackend, RenderDevice, RenderPipelineDescriptor, RenderPipelineId,
    SamplerDescriptor, SamplerId, StaticBindLayoutDescriptor, TextureCopyOrigin, TextureDataLayout,
    TextureDescriptor, TextureDimension, TextureFormat, TextureId, TextureUsages,
    TextureViewDescriptor, TextureViewId, TransientHeapClass, TransientPoolStats,
    TransientResourceRole, UploadRingSlice,
};

use crate::adapter::{Dx12AdapterHardwareIds, select_and_create_device};
use crate::conv::{map_win32_error, to_d3d12_sampler_desc, to_dxgi_view_format};
use crate::device_loss::{DeviceLossSlot, DeviceRemovalWatcher};
use crate::device_transfer::validate_texture_descriptor;
use crate::heaps::{
    DescriptorPool, GlobalSamplerState, MappedUploadChunk, PlacedTextureAllocation,
    SPACE8_INDEX_SRV_SLOTS, TransientPlacedHeapPool, TransientTextureKey,
    build_texture_resource_desc, canonical_sampler_slot,
};
use crate::pso_cache::{Dx12PipelineLibrary, PSO_CACHE_SCHEMA_VERSION};
use crate::recorder::{Dx12CommandBuffer, Dx12CommandRecorder, TrackedResourceKind};
use crate::root_sig::{CachedRootSignature, Dx12BindSlotLayout, RootSignatureCache};

static NEXT_DEVICE_EPOCH: AtomicU64 = AtomicU64::new(1);

const CPU_RTV_POOL_CAPACITY: u32 = 2_048;
const CPU_DSV_POOL_CAPACITY: u32 = 512;
pub(crate) const MAX_VERTEX_BUFFERS: usize = 16;
pub(crate) const MAX_VERTEX_ATTRIBUTES: usize = 32;
pub(crate) const MAX_COLOR_TARGETS: usize = 8;

/// 创建 [`Dx12Device`] 时的可选磁盘 PSO 缓存配置。
#[derive(Clone, Debug, Default)]
pub struct Dx12DeviceOptions {
    /// 离线着色器包整包 SHA-256（进入磁盘 PSO 缓存联合键）。
    pub shader_bundle_sha256: [u8; 32],
    /// 磁盘 PSO 缓存生命周期策略（默认对 WARP 绕过、原子写入、失配自动重建）。
    pub pso_cache_policy: PsoCachePolicy,
    /// 可选磁盘 PSO 缓存文件路径；为 `None` 时不读写磁盘。
    pub pso_cache_path: Option<PathBuf>,
}

/// 原生 Direct3D 12 图形后端入口（实现 [`RenderBackend`]）。
#[derive(Clone, Debug, Default)]
pub struct Dx12Backend {
    options: Dx12DeviceOptions,
}

impl Dx12Backend {
    /// 使用默认选项创建 DX12 后端入口。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 携带磁盘 PSO 缓存选项创建 DX12 后端入口。
    #[must_use]
    pub fn with_options(options: Dx12DeviceOptions) -> Self {
        Self { options }
    }
}

impl RenderBackend for Dx12Backend {
    type Device = Dx12Device;

    fn name(&self) -> &'static str {
        "dx12"
    }

    fn create_headless_device(&self, request: &DeviceRequest) -> Result<Self::Device, GpuError> {
        Dx12Device::create(request, &self.options)
    }
}

/// 包装 Win32 Event `HANDLE` 供主队列围栏同步复用。
pub(crate) struct FenceEvent(pub(crate) HANDLE);

// SAFETY: Win32 Event 内核对象句柄在设备锁保护下串行使用，跨线程传递安全。
unsafe impl Send for FenceEvent {}
// SAFETY: 同上。
unsafe impl Sync for FenceEvent {}

impl Drop for FenceEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` 由 `CreateEventW` 创建且归本对象独占释放。
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

pub(crate) struct Dx12Buffer {
    pub(crate) resource: ID3D12Resource,
    pub(crate) gpu_va: u64,
    pub(crate) logical_size: u64,
    pub(crate) allocated_size: u64,
    pub(crate) usage: BufferUsages,
    pub(crate) state: D3D12_RESOURCE_STATES,
    /// `UPLOAD` / `READBACK` 堆缓冲必须永久停留在固定状态，禁止发射转换屏障。
    pub(crate) is_fixed_state: bool,
    pub(crate) is_internal_upload_ring: bool,
}

pub(crate) enum TextureBacking {
    Committed(ID3D12Resource),
    /// 瞬态 Placed-Heap 纹理（字段内 `resource` 严格先于 `_lease` 析构）。
    Placed(PlacedTextureAllocation),
    /// 外部或交换链后备缓冲借用资源（不归属瞬态池）。
    External(ID3D12Resource),
}

impl TextureBacking {
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        match self {
            Self::Committed(r) | Self::External(r) => r,
            Self::Placed(p) => &p.resource,
        }
    }
}

pub(crate) struct Dx12Texture {
    pub(crate) backing: TextureBacking,
    pub(crate) dimension: TextureDimension,
    pub(crate) size: Extent3d,
    pub(crate) mip_level_count: u32,
    pub(crate) format: TextureFormat,
    pub(crate) usage: TextureUsages,
    pub(crate) state: D3D12_RESOURCE_STATES,
    pub(crate) heap_class: Option<TransientHeapClass>,
    /// 瞬态别名首次激活前禁止 `LoadOp::Load`；在 `Clear`/`DontCare`/`Discard` 后清零。
    pub(crate) needs_aliasing_first_use: bool,
    /// 交换链后备缓冲不计入用户 `live_resource_counts().textures`（由表面帧 RAII 独立管理）。
    pub(crate) is_surface_frame: bool,
}

impl Dx12Texture {
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        self.backing.resource()
    }
}

pub(crate) struct Dx12TextureView {
    pub(crate) texture_id: TextureId,
    pub(crate) resource: ID3D12Resource,
    pub(crate) dimension: TextureDimension,
    pub(crate) size: Extent3d,
    pub(crate) mip_level_count: u32,
    pub(crate) format: TextureFormat,
    pub(crate) usage: TextureUsages,
    pub(crate) rtv_slot: Option<u32>,
    pub(crate) rtv_handle: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
    pub(crate) dsv_slot: Option<u32>,
    pub(crate) dsv_handle: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
    pub(crate) is_surface_frame: bool,
}

pub(crate) struct Dx12Sampler {
    pub(crate) heap_slot: u32,
    pub(crate) owns_slot: bool,
}

#[derive(Clone)]
pub(crate) struct DynamicUboBinding {
    pub(crate) buffer_id: BufferId,
    pub(crate) resource: ID3D12Resource,
    pub(crate) gpu_va: u64,
    pub(crate) base_offset: u64,
    pub(crate) window_size: u64,
    pub(crate) buffer_logical_size: u64,
    pub(crate) is_fixed_state: bool,
}

#[derive(Clone)]
pub(crate) struct BoundResourceRef {
    pub(crate) kind: TrackedResourceKind,
    pub(crate) resource: ID3D12Resource,
    pub(crate) needed_state: D3D12_RESOURCE_STATES,
    pub(crate) is_fixed_state: bool,
}

pub(crate) struct Dx12BindGroup {
    pub(crate) layout_fingerprint: [u8; 32],
    pub(crate) table_slot_start: u32,
    pub(crate) table_slot_count: u32,
    pub(crate) table_gpu_handle: Option<D3D12_GPU_DESCRIPTOR_HANDLE>,
    pub(crate) dynamic_ubos: Vec<DynamicUboBinding>,
    /// 该绑定组引用的全部静态缓冲/纹理及其在着色器读取时所需的 D3D12 状态。
    pub(crate) referenced_resources: Vec<BoundResourceRef>,
    /// 该绑定组内所有作为纹理 SRV 绑定的 `TextureId`（用于绘制前拦截 RTV/SRV 读写冲突）。
    pub(crate) sampled_textures: Vec<TextureId>,
}

pub(crate) struct Dx12RenderPipeline {
    pub(crate) pso: ID3D12PipelineState,
    pub(crate) root_sig: Arc<CachedRootSignature>,
    pub(crate) topology: D3D_PRIMITIVE_TOPOLOGY,
    pub(crate) vertex_strides: Vec<u32>,
    pub(crate) color_formats: Vec<TextureFormat>,
    pub(crate) depth_format: Option<TextureFormat>,
    pub(crate) uses_dual_source_lcd: bool,
}

pub(crate) struct Dx12ComputePipeline {
    pub(crate) pso: ID3D12PipelineState,
    pub(crate) root_sig: Arc<CachedRootSignature>,
}

pub(crate) struct Dx12ExternalTexture {
    pub(crate) handle: ExternalTextureHandle,
    pub(crate) desc: ExternalTextureDesc,
    pub(crate) view: Option<TextureViewId>,
    pub(crate) adopted_texture: Option<TextureId>,
}

#[derive(Default)]
pub(crate) struct RetiredEntry {
    pub(crate) retire_after_fence: u64,
    pub(crate) resources: Vec<ID3D12Resource>,
    pub(crate) pipelines: Vec<ID3D12PipelineState>,
    pub(crate) mapped_chunks: Vec<MappedUploadChunk>,
    pub(crate) cbv_srv_range: Option<(u32, u32)>,
    pub(crate) rtv_slot: Option<u32>,
    pub(crate) dsv_slot: Option<u32>,
    pub(crate) sampler_slot: Option<u32>,
}

pub(crate) struct Dx12DeviceState {
    pub(crate) buffers: HashMap<u64, Dx12Buffer>,
    pub(crate) textures: HashMap<u64, Dx12Texture>,
    pub(crate) texture_views: HashMap<u64, Dx12TextureView>,
    pub(crate) samplers: HashMap<u64, Dx12Sampler>,
    pub(crate) bind_slot_layouts: HashMap<u64, Dx12BindSlotLayout>,
    pub(crate) bind_groups: HashMap<u64, Dx12BindGroup>,
    pub(crate) render_pipelines: HashMap<u64, Dx12RenderPipeline>,
    pub(crate) compute_pipelines: HashMap<u64, Dx12ComputePipeline>,
    pub(crate) external_textures: HashMap<u64, Dx12ExternalTexture>,
    pub(crate) cbv_srv_pool: DescriptorPool,
    pub(crate) rtv_pool: DescriptorPool,
    pub(crate) dsv_pool: DescriptorPool,
    pub(crate) sampler_state: GlobalSamplerState,
    pub(crate) transient_pool: TransientPlacedHeapPool,
    pub(crate) root_sig_cache: RootSignatureCache,
    pub(crate) pso_library: Option<Dx12PipelineLibrary>,
    pub(crate) retired: VecDeque<RetiredEntry>,
    /// 存在未提交命令录制器/命令缓冲期间暂挂的回收条目（避免热槽位与着色器可见描述符在提交前被覆盖）。
    pub(crate) deferred_retirements: Vec<RetiredEntry>,
    /// 存在未提交命令录制器/命令缓冲期间暂挂归还的 Placed-Heap 瞬态纹理。
    pub(crate) deferred_placed_releases: Vec<(u64, PlacedTextureAllocation)>,
    /// 在未提交录制器存活期间被销毁的缓冲/纹理最后已知权威状态（供前置修补与待决上传使用）。
    pub(crate) destroyed_buffer_states: HashMap<u64, D3D12_RESOURCE_STATES>,
    pub(crate) destroyed_texture_states: HashMap<u64, D3D12_RESOURCE_STATES>,
    pub(crate) active_unsubmitted_recorders: u64,
    pub(crate) cmd_allocator_pool: Vec<(u64, ID3D12CommandAllocator)>,
    pub(crate) last_submitted_fence: u64,
    pub(crate) submit_count: u64,
}

impl Dx12DeviceState {
    /// 当无未提交录制器时立即按当前提交围栏入队延迟回收；存在未提交录制器时暂挂直至其提交或销毁。
    pub(crate) fn retire_or_defer(&mut self, mut entry: RetiredEntry) {
        if self.active_unsubmitted_recorders > 0 {
            self.deferred_retirements.push(entry);
        } else {
            entry.retire_after_fence = self.last_submitted_fence;
            self.retired.push_back(entry);
        }
    }

    /// 当最后一个未提交录制器/命令缓冲完成提交或放弃时，将所有暂挂回收与 Placed 纹理统一按 `fence_val` 入队。
    pub(crate) fn flush_deferred_retirements(&mut self, fence_val: u64) {
        for mut item in self.deferred_retirements.drain(..) {
            item.retire_after_fence = fence_val;
            self.retired.push_back(item);
        }
        for (raw_id, alloc) in self.deferred_placed_releases.drain(..) {
            let final_state = self
                .destroyed_texture_states
                .remove(&raw_id)
                .unwrap_or(D3D12_RESOURCE_STATE_COMMON);
            self.transient_pool
                .release_texture(alloc, final_state, fence_val);
        }
        self.destroyed_buffer_states.clear();
        self.destroyed_texture_states.clear();
    }

    pub(crate) fn poll_retirements(&mut self, completed_fence: u64) {
        if completed_fence == u64::MAX {
            return;
        }
        while let Some(front) = self.retired.front() {
            if front.retire_after_fence > completed_fence {
                break;
            }
            let item = self.retired.pop_front().expect("checked front");
            if let Some((start, count)) = item.cbv_srv_range {
                self.cbv_srv_pool.free(start, count);
            }
            if let Some(slot) = item.rtv_slot {
                self.rtv_pool.free(slot, 1);
            }
            if let Some(slot) = item.dsv_slot {
                self.dsv_pool.free(slot, 1);
            }
            if let Some(slot) = item.sampler_slot {
                self.sampler_state.sampler_pool.free(slot, 1);
            }
            drop(item.pipelines);
            drop(item.resources);
            drop(item.mapped_chunks);
        }
    }

    pub(crate) fn acquire_command_allocator(
        &mut self,
        device: &ID3D12Device,
        completed_fence: u64,
    ) -> Result<ID3D12CommandAllocator, GpuError> {
        if completed_fence == u64::MAX {
            return Err(GpuError::DeviceLost {
                message: String::from(
                    "ID3D12Fence::GetCompletedValue returned u64::MAX (device removed)",
                ),
            });
        }
        if let Some(pos) = self
            .cmd_allocator_pool
            .iter()
            .position(|(fence, _)| *fence <= completed_fence)
        {
            let (_, alloc) = self.cmd_allocator_pool.swap_remove(pos);
            // SAFETY: 围栏已完成，重置该命令分配器安全无竞态。
            unsafe {
                alloc
                    .Reset()
                    .map_err(|e| map_win32_error("ID3D12CommandAllocator::Reset", e))?;
            }
            return Ok(alloc);
        }
        // SAFETY: 在有效设备上创建新的 DIRECT 命令分配器。
        unsafe {
            device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .map_err(|e| map_win32_error("CreateCommandAllocator", e))
        }
    }
}

#[derive(Default)]
pub(crate) struct UploadRingState {
    pub(crate) active_id: Option<BufferId>,
    pub(crate) active_chunk: Option<MappedUploadChunk>,
    pub(crate) active_cursor: u64,
    pub(crate) retired_ids: Vec<BufferId>,
    pub(crate) retired_chunks: Vec<MappedUploadChunk>,
    pub(crate) recyclable_chunks: Vec<(u64, MappedUploadChunk)>,
}

pub(crate) enum PendingUploadOp {
    Buffer {
        src_res: ID3D12Resource,
        src_offset: u64,
        dst_id: BufferId,
        dst_res: ID3D12Resource,
        dst_offset: u64,
        size: u64,
    },
    Texture {
        src_res: ID3D12Resource,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
        dst_id: TextureId,
        dst_res: ID3D12Resource,
        dst_subresource: u32,
        dst_origin: Origin3d,
    },
}

#[derive(Default)]
pub(crate) struct PendingUploadsState {
    pub(crate) staging_chunks: Vec<MappedUploadChunk>,
    pub(crate) ops: Vec<PendingUploadOp>,
}

impl PendingUploadsState {
    pub(crate) fn alloc_staging(
        &mut self,
        device: &ID3D12Device,
        alignment: u64,
        size: u64,
    ) -> Result<(ID3D12Resource, u64, &mut [u8]), GpuError> {
        let needs_new = match self.staging_chunks.last() {
            Some(last) => last
                .cursor
                .checked_next_multiple_of(alignment)
                .and_then(|off| off.checked_add(size))
                .is_none_or(|end| end > last.capacity),
            None => true,
        };
        if needs_new {
            let chunk_cap = size.max(256 * 1024);
            self.staging_chunks
                .push(MappedUploadChunk::new(device, chunk_cap)?);
        }
        let chunk = self.staging_chunks.last_mut().expect("chunk just ensured");
        let res = chunk.resource.clone();
        let (off, slice) =
            chunk
                .try_alloc_raw(alignment, size)
                .ok_or_else(|| GpuError::OutOfMemory {
                    message: String::from("pending upload staging allocation failed"),
                })?;
        Ok((res, off, slice))
    }
}

pub(crate) struct Dx12DeviceInner {
    pub(crate) epoch: DeviceEpoch,
    pub(crate) adapter_info: GpuAdapterInfo,
    pub(crate) hardware_ids: Dx12AdapterHardwareIds,
    pub(crate) capabilities: BackendCapabilities,
    pub(crate) next_id: AtomicU64,
    // 严格锁序：1 -> 2 -> 3 -> 4；字段析构顺序确保异步设备移除监听、队列与围栏先于 `fence_event`
    // （防止超时残余事件引用已关闭句柄）及全部子 COM 对象先于 `device` 与 `factory` 释放。
    pub(crate) queue_submit_lock: Mutex<()>,
    pub(crate) upload_ring: Mutex<UploadRingState>,
    pub(crate) pending_uploads: Mutex<PendingUploadsState>,
    pub(crate) state: Mutex<Dx12DeviceState>,
    pub(crate) loss_slot: Arc<DeviceLossSlot>,
    pub(crate) removal_watcher: Mutex<Option<DeviceRemovalWatcher>>,
    pub(crate) queue: ID3D12CommandQueue,
    pub(crate) fence: ID3D12Fence,
    pub(crate) fence_event: FenceEvent,
    pub(crate) device: ID3D12Device,
    pub(crate) factory: IDXGIFactory4,
}

// SAFETY: D3D12 `ID3D12Device` / `ID3D12Fence` / `IDXGIFactory4` COM 方法均为自由线程安全；
// `ID3D12CommandQueue` 提交由 `queue_submit_lock` 串行化，其余全部可变状态均受四层 `Mutex` 保护。
unsafe impl Send for Dx12DeviceInner {}
// SAFETY: 同上，跨线程通过 `Arc<Dx12DeviceInner>` 共享只读与锁保护状态安全。
unsafe impl Sync for Dx12DeviceInner {}

impl Drop for Dx12DeviceInner {
    fn drop(&mut self) {
        {
            let mut watcher = self
                .removal_watcher
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            *watcher = None;
        }
        // 先排空全部已提交 GPU 工作，确保所有 `ID3D12Resource` 安全先于 `ID3D12Heap` 与设备释放。
        let _guard = self.queue_submit_lock.lock().ok();
        let target_fence = {
            if let Ok(mut st) = self.state.lock() {
                st.last_submitted_fence = st.last_submitted_fence.wrapping_add(1);
                st.last_submitted_fence
            } else {
                0
            }
        };
        if target_fence > 0 {
            // SAFETY: 发射最终空闲围栏并按截止时间循环等待直至 `GetCompletedValue() >= target_fence`，
            // 吸收之前超时等待可能遗留的陈旧事件信号，防止提前释放仍在使用中的资源或堆。
            unsafe {
                if self.queue.Signal(&self.fence, target_fence).is_ok() {
                    let deadline = Instant::now() + Duration::from_millis(5_000);
                    loop {
                        let completed = self.fence.GetCompletedValue();
                        if completed == u64::MAX || completed >= target_fence {
                            break;
                        }
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        if self
                            .fence
                            .SetEventOnCompletion(target_fence, self.fence_event.0)
                            .is_err()
                        {
                            break;
                        }
                        let wait_ms = rem.as_millis().min(u128::from(u32::MAX - 1)) as u32;
                        let wait = WaitForSingleObject(self.fence_event.0, wait_ms);
                        if wait != WAIT_OBJECT_0 && wait != WAIT_TIMEOUT {
                            break;
                        }
                    }
                }
            }
        }
        if let Ok(mut pending) = self.pending_uploads.lock() {
            pending.ops.clear();
            pending.staging_chunks.clear();
        }
        if let Ok(mut ring) = self.upload_ring.lock() {
            ring.active_chunk = None;
            ring.retired_chunks.clear();
            ring.recyclable_chunks.clear();
        }
        if let Ok(mut st) = self.state.lock() {
            if let Some(ref mut lib) = st.pso_library {
                let _ = lib.flush_to_disk();
            }
            st.pso_library = None;
            st.deferred_retirements.clear();
            st.deferred_placed_releases.clear();
            st.destroyed_buffer_states.clear();
            st.destroyed_texture_states.clear();
            st.retired.clear();
            st.bind_groups.clear();
            st.texture_views.clear();
            st.textures.clear();
            st.buffers.clear();
            st.render_pipelines.clear();
            st.compute_pipelines.clear();
            st.root_sig_cache.clear();
            st.cmd_allocator_pool.clear();
            // 最后清空 Placed-Heap 池：此时全部活跃/空闲 `ID3D12Resource` 均已释放，可安全释放 `ID3D12Heap`。
            st.transient_pool.clear_all();
        }
    }
}

/// 原生 Direct3D 12 GPU 设备句柄（内部引用计数共享，可低成本克隆）。
#[derive(Clone)]
pub struct Dx12Device {
    pub(crate) inner: Arc<Dx12DeviceInner>,
}

impl Dx12Device {
    /// 按 [`DeviceRequest`] 与可选磁盘 PSO 缓存配置创建原生 D3D12 设备。
    pub fn create(request: &DeviceRequest, options: &Dx12DeviceOptions) -> Result<Self, GpuError> {
        let selected = select_and_create_device(request)?;

        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            Priority: 0,
            Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
            NodeMask: 0,
        };
        // SAFETY: `selected.device` 刚通过双重硬件门禁创建，创建主 DIRECT 图形队列与围栏事件。
        let (queue, fence, fence_event) = unsafe {
            let queue: ID3D12CommandQueue = selected
                .device
                .CreateCommandQueue(&queue_desc)
                .map_err(|e| map_win32_error("CreateCommandQueue", e))?;
            let fence: ID3D12Fence = selected
                .device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .map_err(|e| map_win32_error("CreateFence", e))?;
            let ev = CreateEventW(None, false, false, None)
                .map_err(|e| map_win32_error("CreateEventW", e))?;
            (queue, fence, FenceEvent(ev))
        };

        let non_sampler_cap = request
            .max_non_sampler_bindings
            .clamp(4_096, 65_536)
            .saturating_add(SPACE8_INDEX_SRV_SLOTS);
        let cbv_srv_pool = DescriptorPool::new(
            &selected.device,
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            non_sampler_cap,
            true,
            SPACE8_INDEX_SRV_SLOTS,
        )?;
        let rtv_pool = DescriptorPool::new(
            &selected.device,
            D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            CPU_RTV_POOL_CAPACITY,
            false,
            0,
        )?;
        let dsv_pool = DescriptorPool::new(
            &selected.device,
            D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
            CPU_DSV_POOL_CAPACITY,
            false,
            0,
        )?;
        let sampler_state = GlobalSamplerState::new(&selected.device, &cbv_srv_pool)?;

        let lib_key = PsoCacheKey {
            adapter_luid: selected.hardware_ids.adapter_luid,
            vendor_id: selected.hardware_ids.vendor_id,
            device_id: selected.hardware_ids.device_id,
            subsys_id: selected.hardware_ids.subsys_id,
            revision: selected.hardware_ids.revision,
            driver_version: selected.hardware_ids.driver_version,
            shader_bundle_sha256: options.shader_bundle_sha256,
            root_sig_hash: [0u8; 32],
            pso_desc_hash: [0u8; 32],
            schema_version: PSO_CACHE_SCHEMA_VERSION,
        };
        let pso_library = if options.pso_cache_path.is_some() {
            Dx12PipelineLibrary::open_or_create(
                &selected.device,
                &selected.adapter_info,
                lib_key,
                options.pso_cache_policy,
                options.pso_cache_path.clone(),
            )?
        } else {
            None
        };

        let epoch = DeviceEpoch::new(NEXT_DEVICE_EPOCH.fetch_add(1, Ordering::Relaxed))
            .expect("device epoch non-zero");

        let state = Dx12DeviceState {
            buffers: HashMap::new(),
            textures: HashMap::new(),
            texture_views: HashMap::new(),
            samplers: HashMap::new(),
            bind_slot_layouts: HashMap::new(),
            bind_groups: HashMap::new(),
            render_pipelines: HashMap::new(),
            compute_pipelines: HashMap::new(),
            external_textures: HashMap::new(),
            cbv_srv_pool,
            rtv_pool,
            dsv_pool,
            sampler_state,
            transient_pool: TransientPlacedHeapPool::new(request.suballocated_block_bytes),
            root_sig_cache: RootSignatureCache::default(),
            pso_library,
            retired: VecDeque::new(),
            deferred_retirements: Vec::new(),
            deferred_placed_releases: Vec::new(),
            destroyed_buffer_states: HashMap::new(),
            destroyed_texture_states: HashMap::new(),
            active_unsubmitted_recorders: 0,
            cmd_allocator_pool: Vec::new(),
            last_submitted_fence: 0,
            submit_count: 0,
        };

        Ok(Self {
            inner: Arc::new(Dx12DeviceInner {
                epoch,
                factory: selected.factory,
                device: selected.device,
                queue,
                fence,
                fence_event,
                adapter_info: selected.adapter_info,
                hardware_ids: selected.hardware_ids,
                capabilities: selected.capabilities,
                next_id: AtomicU64::new(1),
                queue_submit_lock: Mutex::new(()),
                upload_ring: Mutex::new(UploadRingState::default()),
                pending_uploads: Mutex::new(PendingUploadsState::default()),
                state: Mutex::new(state),
                loss_slot: Arc::new(DeviceLossSlot::new()),
                removal_watcher: Mutex::new(None),
            }),
        })
    }

    /// 返回适配器硬件身份（LUID / PCI ID / 驱动版本）。
    #[must_use]
    pub fn hardware_ids(&self) -> Dx12AdapterHardwareIds {
        self.inner.hardware_ids
    }

    /// 返回底层 DXGI 工厂克隆（供表面创建与 DirectComposition 集成使用）。
    #[must_use]
    pub fn dxgi_factory(&self) -> &IDXGIFactory4 {
        &self.inner.factory
    }

    /// 返回底层 `ID3D12Device` 引用。
    #[must_use]
    pub fn raw_device(&self) -> &ID3D12Device {
        &self.inner.device
    }

    /// 返回底层主 `ID3D12CommandQueue` 引用。
    #[must_use]
    pub fn raw_command_queue(&self) -> &ID3D12CommandQueue {
        &self.inner.queue
    }

    /// 累计已提交命令缓冲次数（供零多提交诊断与测试断言使用）。
    #[must_use]
    pub fn submit_count(&self) -> u64 {
        self.inner
            .state
            .lock()
            .expect("dx12 state lock")
            .submit_count
    }

    /// 立即将磁盘 PSO 缓存库刷盘（未启用或无新 PSO 时返回 `Ok(false)`）。
    pub fn flush_pso_cache_to_disk(&self) -> Result<bool, GpuError> {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        match st.pso_library.as_mut() {
            Some(lib) => lib.flush_to_disk(),
            None => Ok(false),
        }
    }

    /// 查询当前设备是否已丢失，若丢失则返回带当前纪元的 [`DeviceLossEvent`]。
    #[must_use]
    pub fn poll_device_loss(&self) -> Option<DeviceLossEvent> {
        self.poll_device_loss_impl()
    }

    /// 采纳外部或交换链已创建的 `ID3D12Resource` 为 [`TextureId`] 与 [`TextureViewId`]（不参与瞬态别名池）。
    pub(crate) fn adopt_external_texture_resource(
        &self,
        resource: ID3D12Resource,
        size: Extent3d,
        format: TextureFormat,
        usage: TextureUsages,
        initial_state: D3D12_RESOURCE_STATES,
        is_surface_frame: bool,
    ) -> Result<(TextureId, TextureViewId), GpuError> {
        let tex_raw = self.alloc_raw_id();
        let tex_id = TextureId::from_raw(tex_raw).expect("non-zero id");
        {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.textures.insert(
                tex_raw,
                Dx12Texture {
                    backing: TextureBacking::External(resource),
                    dimension: TextureDimension::D2,
                    size,
                    mip_level_count: 1,
                    format,
                    usage,
                    state: initial_state,
                    heap_class: None,
                    needs_aliasing_first_use: false,
                    is_surface_frame,
                },
            );
        }
        match self.create_texture_view_inner(
            tex_id,
            &TextureViewDescriptor::default(),
            is_surface_frame,
        ) {
            Ok(view_id) => Ok((tex_id, view_id)),
            Err(err) => {
                self.destroy_texture(tex_id);
                Err(err)
            }
        }
    }

    pub(crate) fn alloc_raw_id(&self) -> u64 {
        self.inner.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn completed_fence_value(&self) -> u64 {
        // SAFETY: `GetCompletedValue` 为线程安全无副作用查询。
        unsafe { self.inner.fence.GetCompletedValue() }
    }

    fn create_texture_view_inner(
        &self,
        texture: TextureId,
        desc: &TextureViewDescriptor<'_>,
        is_surface_frame: bool,
    ) -> Result<TextureViewId, GpuError> {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);

        let (res, tex_dim, tex_size, mip_count, tex_fmt, tex_usage, tex_is_surface) = {
            let Some(tex) = st.textures.get(&texture.raw()) else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("unknown texture id {}", texture.raw()),
                });
            };
            (
                tex.resource().clone(),
                tex.dimension,
                tex.size,
                tex.mip_level_count,
                tex.format,
                tex.usage,
                tex.is_surface_frame,
            )
        };

        let view_dim = desc.dimension.unwrap_or(tex_dim);
        if view_dim != tex_dim {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "texture view dimension {view_dim:?} does not match texture dimension {tex_dim:?}"
                ),
            });
        }
        let view_fmt = desc.format.unwrap_or(tex_fmt);
        let allowed_swapchain_srgb_cast = tex_is_surface
            && matches!(
                (tex_fmt, view_fmt),
                (TextureFormat::Bgra8Unorm, TextureFormat::Bgra8UnormSrgb)
                    | (TextureFormat::Bgra8UnormSrgb, TextureFormat::Bgra8Unorm)
            );
        if view_fmt != tex_fmt && !allowed_swapchain_srgb_cast {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "texture view format {view_fmt:?} incompatible with texture format {tex_fmt:?}"
                ),
            });
        }

        let mut rtv_slot = None;
        let mut rtv_handle = None;
        let mut dsv_slot = None;
        let mut dsv_handle = None;

        if tex_usage.contains(TextureUsages::RENDER_ATTACHMENT) && view_dim == TextureDimension::D2
        {
            if view_fmt.is_depth() {
                let slot = st.dsv_pool.alloc(1).ok_or_else(|| GpuError::OutOfMemory {
                    message: String::from("D3D12 DSV descriptor heap exhausted"),
                })?;
                let cpu = st.dsv_pool.cpu_handle(slot);
                let dsv_desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
                    Format: to_dxgi_view_format(view_fmt),
                    ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                    Flags: D3D12_DSV_FLAG_NONE,
                    Anonymous:
                        windows::Win32::Graphics::Direct3D12::D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_DSV { MipSlice: 0 },
                        },
                };
                // SAFETY: `res` 具有 `ALLOW_DEPTH_STENCIL` 标志且 `cpu` 指向新分配的独占 DSV 槽。
                unsafe {
                    self.inner
                        .device
                        .CreateDepthStencilView(&res, Some(&dsv_desc), cpu);
                }
                dsv_slot = Some(slot);
                dsv_handle = Some(cpu);
            } else {
                let slot = st.rtv_pool.alloc(1).ok_or_else(|| GpuError::OutOfMemory {
                    message: String::from("D3D12 RTV descriptor heap exhausted"),
                })?;
                let cpu = st.rtv_pool.cpu_handle(slot);
                let rtv_desc = D3D12_RENDER_TARGET_VIEW_DESC {
                    Format: to_dxgi_view_format(view_fmt),
                    ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
                    Anonymous:
                        windows::Win32::Graphics::Direct3D12::D3D12_RENDER_TARGET_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_RTV {
                                MipSlice: 0,
                                PlaneSlice: 0,
                            },
                        },
                };
                // SAFETY: `res` 具有 `ALLOW_RENDER_TARGET` 标志且 `cpu` 指向新分配的独占 RTV 槽。
                unsafe {
                    self.inner
                        .device
                        .CreateRenderTargetView(&res, Some(&rtv_desc), cpu);
                }
                rtv_slot = Some(slot);
                rtv_handle = Some(cpu);
            }
        }

        let raw = self.alloc_raw_id();
        st.texture_views.insert(
            raw,
            Dx12TextureView {
                texture_id: texture,
                resource: res,
                dimension: view_dim,
                size: tex_size,
                mip_level_count: mip_count,
                format: view_fmt,
                usage: tex_usage,
                rtv_slot,
                rtv_handle,
                dsv_slot,
                dsv_handle,
                is_surface_frame,
            },
        );
        Ok(TextureViewId::from_raw(raw).expect("non-zero id"))
    }
}

impl RenderDevice for Dx12Device {
    type CommandBuffer = Dx12CommandBuffer;
    type Recorder = Dx12CommandRecorder;

    fn epoch(&self) -> DeviceEpoch {
        self.inner.epoch
    }

    fn adapter_info(&self) -> &GpuAdapterInfo {
        &self.inner.adapter_info
    }

    fn capabilities(&self) -> &BackendCapabilities {
        &self.inner.capabilities
    }

    fn create_buffer(&self, desc: &BufferDescriptor<'_>) -> Result<BufferId, GpuError> {
        if desc.size == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("buffer size must be non-zero"),
            });
        }
        if desc.usage == BufferUsages::EMPTY {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("buffer usage must be non-empty"),
            });
        }
        if desc.usage.contains(BufferUsages::MAP_READ)
            && desc.usage.contains(BufferUsages::MAP_WRITE)
        {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("buffer cannot combine MAP_READ and MAP_WRITE"),
            });
        }
        if desc.usage.contains(BufferUsages::MAP_WRITE)
            && desc.usage.contains(BufferUsages::COPY_DST)
        {
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "D3D12 UPLOAD heap (MAP_WRITE) is fixed GENERIC_READ and cannot enable COPY_DST",
                ),
            });
        }
        if desc.usage.contains(BufferUsages::MAP_READ)
            && (desc.usage.contains(BufferUsages::COPY_SRC)
                || desc.usage.contains(BufferUsages::VERTEX)
                || desc.usage.contains(BufferUsages::INDEX)
                || desc.usage.contains(BufferUsages::UNIFORM)
                || desc.usage.contains(BufferUsages::STORAGE))
        {
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "D3D12 READBACK heap (MAP_READ) is fixed COPY_DEST and cannot be read by GPU",
                ),
            });
        }

        // CBV 视图要求 256 字节对齐容量；RAW SRV (`ByteAddressBuffer`) 要求 4 字节对齐容量。
        let mut alloc_size = desc.size;
        if desc.usage.contains(BufferUsages::UNIFORM) {
            alloc_size = alloc_size.checked_next_multiple_of(256).ok_or_else(|| {
                GpuError::InvalidDescriptor {
                    message: String::from("uniform buffer 256B alignment overflow"),
                }
            })?;
        } else if desc.usage.contains(BufferUsages::STORAGE) {
            alloc_size = alloc_size.checked_next_multiple_of(4).ok_or_else(|| {
                GpuError::InvalidDescriptor {
                    message: String::from("storage buffer 4B alignment overflow"),
                }
            })?;
        }

        let (heap_type, initial_state, is_fixed_state) =
            if desc.usage.contains(BufferUsages::MAP_READ) {
                (
                    D3D12_HEAP_TYPE_READBACK,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    true,
                )
            } else if desc.usage.contains(BufferUsages::MAP_WRITE) {
                (
                    D3D12_HEAP_TYPE_UPLOAD,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                    true,
                )
            } else {
                (D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, false)
            };

        let heap_props = D3D12_HEAP_PROPERTIES {
            Type: heap_type,
            ..Default::default()
        };
        let d3d_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: alloc_size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: if !is_fixed_state && desc.usage.contains(BufferUsages::STORAGE) {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            },
        };

        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: `heap_props`、`d3d_desc` 与 `initial_state` 严格匹配 D3D12 堆类型状态约束。
        unsafe {
            self.inner
                .device
                .CreateCommittedResource(
                    &heap_props,
                    D3D12_HEAP_FLAG_NONE,
                    &d3d_desc,
                    initial_state,
                    None,
                    &mut resource,
                )
                .map_err(|e| map_win32_error("CreateCommittedResource(buffer)", e))?;
        }
        let resource = resource.ok_or_else(|| GpuError::OutOfMemory {
            message: String::from("CreateCommittedResource returned null buffer"),
        })?;
        // SAFETY: 缓冲资源创建成功，查询其只读 GPU 虚拟地址安全。
        let gpu_va = unsafe { resource.GetGPUVirtualAddress() };

        let raw = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);
        st.buffers.insert(
            raw,
            Dx12Buffer {
                resource,
                gpu_va,
                logical_size: desc.size,
                allocated_size: alloc_size,
                usage: desc.usage,
                state: initial_state,
                is_fixed_state,
                is_internal_upload_ring: false,
            },
        );
        Ok(BufferId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_buffer(&self, id: BufferId) {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);
        if let Some(buf) = st.buffers.remove(&id.raw()) {
            if st.active_unsubmitted_recorders > 0 && !buf.is_fixed_state {
                st.destroyed_buffer_states.insert(id.raw(), buf.state);
            }
            st.retire_or_defer(RetiredEntry {
                resources: vec![buf.resource],
                ..Default::default()
            });
        }
    }

    fn write_buffer(&self, buffer: BufferId, offset: u64, data: &[u8]) -> Result<(), GpuError> {
        self.write_buffer_impl(buffer, offset, data)
    }

    fn stage_upload_slice(&self, alignment: u64, data: &[u8]) -> Result<UploadRingSlice, GpuError> {
        self.stage_upload_slice_impl(alignment, data)
    }

    fn reset_upload_ring(&self) {
        self.reset_upload_ring_impl();
    }

    fn create_texture(&self, desc: &TextureDescriptor<'_>) -> Result<TextureId, GpuError> {
        validate_texture_descriptor(desc, &self.inner.capabilities)?;
        let d3d_desc = build_texture_resource_desc(
            desc.dimension,
            desc.size,
            desc.mip_level_count,
            desc.format,
            desc.usage,
        );
        let heap_props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: `d3d_desc` 已通过维度/格式/mip 校验，在 DEFAULT 堆创建常驻纹理。
        unsafe {
            self.inner
                .device
                .CreateCommittedResource(
                    &heap_props,
                    D3D12_HEAP_FLAG_NONE,
                    &d3d_desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut resource,
                )
                .map_err(|e| map_win32_error("CreateCommittedResource(texture)", e))?;
        }
        let resource = resource.ok_or_else(|| GpuError::OutOfMemory {
            message: String::from("CreateCommittedResource returned null texture"),
        })?;

        let raw = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);
        st.textures.insert(
            raw,
            Dx12Texture {
                backing: TextureBacking::Committed(resource),
                dimension: desc.dimension,
                size: desc.size,
                mip_level_count: desc.mip_level_count,
                format: desc.format,
                usage: desc.usage,
                state: D3D12_RESOURCE_STATE_COMMON,
                heap_class: None,
                needs_aliasing_first_use: false,
                is_surface_frame: false,
            },
        );
        Ok(TextureId::from_raw(raw).expect("non-zero id"))
    }

    fn create_texture_view(
        &self,
        texture: TextureId,
        desc: &TextureViewDescriptor<'_>,
    ) -> Result<TextureViewId, GpuError> {
        self.create_texture_view_inner(texture, desc, false)
    }

    fn destroy_texture(&self, id: TextureId) {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);
        if let Some(tex) = st.textures.remove(&id.raw()) {
            if st.active_unsubmitted_recorders > 0 {
                st.destroyed_texture_states.insert(id.raw(), tex.state);
            }
            let fv = st.last_submitted_fence;
            match tex.backing {
                TextureBacking::Committed(res) | TextureBacking::External(res) => {
                    st.retire_or_defer(RetiredEntry {
                        resources: vec![res],
                        ..Default::default()
                    });
                }
                TextureBacking::Placed(alloc) => {
                    if st.active_unsubmitted_recorders > 0 {
                        st.deferred_placed_releases.push((id.raw(), alloc));
                    } else {
                        st.transient_pool.release_texture(alloc, tex.state, fv);
                    }
                }
            }
        }
    }

    fn destroy_texture_view(&self, id: TextureViewId) {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);
        if let Some(view) = st.texture_views.remove(&id.raw()) {
            st.retire_or_defer(RetiredEntry {
                resources: vec![view.resource],
                rtv_slot: view.rtv_slot,
                dsv_slot: view.dsv_slot,
                ..Default::default()
            });
        }
    }

    fn texture_view_info(&self, view: TextureViewId) -> Option<(TextureFormat, u32, u32)> {
        let st = self.inner.state.lock().expect("dx12 state lock");
        let v = st.texture_views.get(&view.raw())?;
        Some((v.format, v.size.width, v.size.height))
    }

    fn write_texture_region(
        &self,
        dst: TextureCopyOrigin,
        data: &[u8],
        layout: TextureDataLayout,
        extent: Extent3d,
    ) -> Result<(), GpuError> {
        self.write_texture_region_impl(dst, data, layout, extent)
    }

    fn create_sampler(&self, desc: &SamplerDescriptor<'_>) -> Result<SamplerId, GpuError> {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);

        let (heap_slot, owns_slot) = match canonical_sampler_slot(desc) {
            Some(slot) => (slot, false),
            None => {
                let slot = st.sampler_state.sampler_pool.alloc(1).ok_or_else(|| {
                    GpuError::OutOfMemory {
                        message: String::from("nagaSamplerHeap[2048] dynamic slots exhausted"),
                    }
                })?;
                let d3d_desc = to_d3d12_sampler_desc(desc);
                let cpu = st.sampler_state.sampler_pool.cpu_handle(slot);
                // SAFETY: `slot` 为刚分配的独占采样器堆槽，写入非比较采样器描述。
                unsafe {
                    self.inner.device.CreateSampler(&d3d_desc, cpu);
                }
                (slot, true)
            }
        };

        let raw = self.alloc_raw_id();
        st.samplers.insert(
            raw,
            Dx12Sampler {
                heap_slot,
                owns_slot,
            },
        );
        Ok(SamplerId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_sampler(&self, id: SamplerId) {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        let completed = self.completed_fence_value();
        st.poll_retirements(completed);
        if let Some(sampler) = st.samplers.remove(&id.raw())
            && sampler.owns_slot
        {
            st.retire_or_defer(RetiredEntry {
                sampler_slot: Some(sampler.heap_slot),
                ..Default::default()
            });
        }
    }

    fn create_bind_slot_layout(
        &self,
        desc: &StaticBindLayoutDescriptor<'_>,
    ) -> Result<BindSlotLayoutId, GpuError> {
        let layout = Dx12BindSlotLayout::from_entries(desc.entries)?;
        let raw = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        st.bind_slot_layouts.insert(raw, layout);
        Ok(BindSlotLayoutId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_bind_slot_layout(&self, id: BindSlotLayoutId) {
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        st.bind_slot_layouts.remove(&id.raw());
    }

    fn create_bind_group(&self, desc: &BindGroupDescriptor<'_>) -> Result<BindGroupId, GpuError> {
        self.create_bind_group_impl(desc)
    }

    fn destroy_bind_group(&self, id: BindGroupId) {
        self.destroy_bind_group_impl(id);
    }

    fn create_render_pipeline(
        &self,
        desc: &RenderPipelineDescriptor<'_>,
    ) -> Result<RenderPipelineId, GpuError> {
        self.create_render_pipeline_impl(desc)
    }

    fn destroy_render_pipeline(&self, id: RenderPipelineId) {
        self.destroy_render_pipeline_impl(id);
    }

    fn create_compute_pipeline(
        &self,
        desc: &ComputePipelineDescriptor<'_>,
    ) -> Result<ComputePipelineId, GpuError> {
        self.create_compute_pipeline_impl(desc)
    }

    fn destroy_compute_pipeline(&self, id: ComputePipelineId) {
        self.destroy_compute_pipeline_impl(id);
    }

    fn acquire_transient_texture(
        &self,
        role: TransientResourceRole,
        desc: &TextureDescriptor<'_>,
    ) -> Result<(TextureId, TextureViewId), GpuError> {
        validate_texture_descriptor(desc, &self.inner.capabilities)?;
        let heap_class = role.heap_class();
        if heap_class == TransientHeapClass::RtDsTexturesOnly
            && !desc.usage.contains(TextureUsages::RENDER_ATTACHMENT)
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "transient texture for role {role:?} (RtDsTexturesOnly) must include RENDER_ATTACHMENT usage"
                ),
            });
        }

        let key = TransientTextureKey {
            dimension: desc.dimension,
            size: desc.size,
            mip_level_count: desc.mip_level_count,
            format: desc.format,
            usage: desc.usage,
        };
        let completed = self.completed_fence_value();
        let raw = self.alloc_raw_id();
        let tex_id = TextureId::from_raw(raw).expect("non-zero id");
        {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            st.poll_retirements(completed);
            let (alloc, initial_state, _reused) =
                st.transient_pool
                    .acquire_texture(&self.inner.device, role, key, completed)?;
            st.textures.insert(
                raw,
                Dx12Texture {
                    backing: TextureBacking::Placed(alloc),
                    dimension: desc.dimension,
                    size: desc.size,
                    mip_level_count: desc.mip_level_count,
                    format: desc.format,
                    usage: desc.usage,
                    state: initial_state,
                    heap_class: Some(heap_class),
                    // 凡从 Placed-Heap 分配或复用，首次写入均强制 Clear/Discard，禁止 Load。
                    needs_aliasing_first_use: true,
                    is_surface_frame: false,
                },
            );
        }

        match self.create_texture_view(tex_id, &TextureViewDescriptor::default()) {
            Ok(view_id) => Ok((tex_id, view_id)),
            Err(err) => {
                self.destroy_texture(tex_id);
                Err(err)
            }
        }
    }

    fn release_transient_texture(&self, texture: TextureId, view: TextureViewId) {
        self.destroy_texture_view(view);
        self.destroy_texture(texture);
    }

    fn transient_pool_stats(&self) -> TransientPoolStats {
        let st = self.inner.state.lock().expect("dx12 state lock");
        st.transient_pool.stats()
    }

    fn register_external_texture(
        &self,
        desc: ExternalTextureDesc,
    ) -> Result<ExternalTextureHandle, GpuError> {
        if desc.width == 0 || desc.height == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("external texture dimensions must be non-zero"),
            });
        }
        let raw = self.alloc_raw_id();
        let handle = ExternalTextureHandle::new(raw, 1, self.inner.epoch).expect("non-zero id");
        let mut st = self.inner.state.lock().expect("dx12 state lock");
        st.external_textures.insert(
            raw,
            Dx12ExternalTexture {
                handle,
                desc,
                view: None,
                adopted_texture: None,
            },
        );
        Ok(handle)
    }

    fn unregister_external_texture(&self, handle: ExternalTextureHandle) {
        let adopted = {
            let mut st = self.inner.state.lock().expect("dx12 state lock");
            if st
                .external_textures
                .get(&handle.id())
                .is_some_and(|e| e.handle == handle)
            {
                st.external_textures
                    .remove(&handle.id())
                    .and_then(|e| e.adopted_texture)
            } else {
                None
            }
        };
        if let Some(tex_id) = adopted {
            self.destroy_texture(tex_id);
        }
    }

    fn is_external_texture_valid(&self, handle: ExternalTextureHandle) -> bool {
        if handle.epoch() != self.inner.epoch {
            return false;
        }
        let st = self.inner.state.lock().expect("dx12 state lock");
        st.external_textures
            .get(&handle.id())
            .is_some_and(|e| e.handle == handle)
    }

    fn create_command_recorder(&self, _label: Option<&str>) -> Self::Recorder {
        Dx12CommandRecorder::new(self.clone())
    }

    fn finish_recorder(&self, recorder: Self::Recorder) -> Self::CommandBuffer {
        recorder.finish()
    }

    fn submit(&self, command_buffer: Self::CommandBuffer) -> Result<(), GpuError> {
        command_buffer.submit_on(self)
    }

    fn readback_texture(
        &self,
        texture: TextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, GpuError> {
        self.readback_texture_impl(texture, extent, format)
    }

    fn signal_and_wait_fence(&self, timeout_ms: u32) -> Result<bool, GpuError> {
        self.signal_and_wait_fence_impl(timeout_ms)
    }

    fn live_resource_counts(&self) -> LiveResourceCounts {
        let st = self.inner.state.lock().expect("dx12 state lock");
        LiveResourceCounts {
            buffers: st
                .buffers
                .values()
                .filter(|b| !b.is_internal_upload_ring)
                .count(),
            textures: st.textures.values().filter(|t| !t.is_surface_frame).count(),
            texture_views: st
                .texture_views
                .values()
                .filter(|v| !v.is_surface_frame)
                .count(),
            samplers: st.samplers.len(),
            bind_slot_layouts: st.bind_slot_layouts.len(),
            bind_groups: st.bind_groups.len(),
            render_pipelines: st.render_pipelines.len(),
            compute_pipelines: st.compute_pipelines.len(),
            external_textures: st.external_textures.len(),
        }
    }
}
