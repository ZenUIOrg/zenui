//! Apple Metal 3/4 原生设备、管线、`MTLBinaryArchive` 与资源管理实现（`#[cfg(target_os = "macos")]`）。
//!
//! 关键不变量：
//! - 全部纹理统一采用 `MTLStorageMode::Private`，兼容 Apple Silicon、离散 Intel/AMD Mac 与 `CAMetalDrawable`，
//!   由 `write_texture_region_impl` 通过共享暂存缓冲 Blit 写入，杜绝 `Managed` 同步风险；
//! - 全部缓冲/纹理/采样器句柄在 `create_bind_group` 期解析并持有强引用（`Retained`），
//!   `destroy_buffer` / `destroy_texture` 经 `MTLSharedEvent` 围栏退役队列延迟回收，零在途 UAF；
//! - 严格锁序：`queue_submit_lock < state`，串行化队列提交、围栏递增与主机读写访问。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSArray, NSRange, NSString};
use objc2_metal::{
    MTLBinaryArchive, MTLBuffer, MTLCommandBuffer, MTLCommandQueue, MTLComputePipelineDescriptor,
    MTLComputePipelineState, MTLCreateSystemDefaultDevice, MTLDepthStencilDescriptor,
    MTLDepthStencilState, MTLDevice, MTLEvent, MTLLibrary, MTLPipelineOption,
    MTLRenderPipelineDescriptor, MTLRenderPipelineState, MTLResourceOptions, MTLSamplerDescriptor,
    MTLSamplerState, MTLSharedEvent, MTLStorageMode, MTLTexture, MTLTextureDescriptor,
    MTLTextureType, MTLVertexDescriptor, MTLVertexStepFunction,
};
use zenui_gpu::{
    BackendCapabilities, BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId,
    BindSlotResource, BindingSlotKind, BufferBindingLimits, BufferDescriptor, BufferId,
    BufferUsages, ColorSpaceSupportFlags, CompareFunction, ComputePipelineDescriptor,
    ComputePipelineId, DeviceEpoch, DeviceRequest, DynamicUboSpec, Extent3d, ExternalTextureDesc,
    ExternalTextureHandle, GpuAdapterInfo, GpuError, LiveResourceCounts, PrimitiveTopology,
    PsoCacheKey, PsoCachePolicy, ReadbackPixels, RenderBackend, RenderDevice,
    RenderPipelineDescriptor, RenderPipelineId, RenderPipelineLimits, SamplerDescriptor, SamplerId,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, TextureCopyOrigin, TextureDataLayout,
    TextureDescriptor, TextureDimension, TextureFormat, TextureId, TextureUsages,
    TextureViewDescriptor, TextureViewId, TransientPoolStats, TransientResourceRole,
    UploadRingSlice, ValidatedTexMeta, canonicalize_bind_slot_layout, mip_extent,
    validate_buffer_binding, validate_buffer_descriptor, validate_compute_pipeline_common,
    validate_render_pipeline_common, validate_stage_upload_slice, validate_texture_descriptor,
    validate_texture_view_descriptor, validate_write_buffer,
};

use crate::abi::{
    DUMMY_SIZES_BUFFER_MIN_BYTES, MAX_MSL_RESOURCE_BUFFER_SLOTS, MAX_MSL_VERTEX_BUFFER_SLOTS,
    MetalSlotPlan, build_metal_slot_plan, map_vertex_buffer_slot,
};
use crate::archive::METAL_ARCHIVE_SCHEMA_VERSION;
use crate::native_conv::{
    to_mtl_address_mode, to_mtl_blend_factor, to_mtl_blend_op, to_mtl_color_write, to_mtl_compare,
    to_mtl_filter, to_mtl_mip_filter, to_mtl_pixel_format, to_mtl_step_function,
    to_mtl_texture_usage, to_mtl_vertex_format,
};
use crate::native_recorder::{
    MetalCommandBuffer, MetalCommandRecorder, copy_bytes_to_shared_buffer,
};
use crate::native_surface::{
    compile_metal_library, load_or_create_binary_archive, persist_binary_archive,
};

static NEXT_METAL_EPOCH: AtomicU64 = AtomicU64::new(1);

/// 创建原生 [`MetalDevice`] 的可选参数。
#[derive(Clone, Debug, Default)]
pub struct MetalDeviceOptions {
    /// 磁盘 `MTLBinaryArchive` 缓存策略。
    pub archive_policy: PsoCachePolicy,
    /// 可选磁盘缓存路径。
    pub archive_path: Option<PathBuf>,
    /// 离线着色器总包 SHA-256。
    pub shader_bundle_sha256: [u8; 32],
}

/// 顶层 Apple Metal 后端入口。
#[derive(Clone, Debug, Default)]
pub struct MetalBackend {
    options: MetalDeviceOptions,
}

impl MetalBackend {
    /// 使用默认选项创建 Metal 后端。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 使用显式归档缓存选项创建 Metal 后端。
    #[must_use]
    pub fn with_options(options: MetalDeviceOptions) -> Self {
        Self { options }
    }
}

impl RenderBackend for MetalBackend {
    type Device = MetalDevice;

    fn name(&self) -> &'static str {
        "metal"
    }

    fn create_headless_device(&self, request: &DeviceRequest) -> Result<Self::Device, GpuError> {
        MetalDevice::new(request, &self.options)
    }
}

struct MetalBufferEntry {
    raw: Retained<ProtocolObject<dyn MTLBuffer>>,
    size: u64,
    usage: BufferUsages,
}

struct MetalTextureEntry {
    raw: Retained<ProtocolObject<dyn MTLTexture>>,
    meta: ValidatedTexMeta,
    is_surface_frame: bool,
}

struct MetalTextureViewEntry {
    texture_id: TextureId,
    raw: Retained<ProtocolObject<dyn MTLTexture>>,
    meta: ValidatedTexMeta,
    base_mip_level: u32,
    mip_level_count: u32,
    is_surface_frame: bool,
}

#[derive(Clone)]
struct MetalBindSlotLayout {
    entries: Vec<StaticBindSlotEntry>,
    fingerprint: [u8; 32],
}

#[derive(Clone)]
pub(crate) enum MetalResolvedResource {
    Buffer {
        raw: Retained<ProtocolObject<dyn MTLBuffer>>,
        offset: u64,
        is_dynamic_uniform: bool,
    },
    Texture(Retained<ProtocolObject<dyn MTLTexture>>),
    Sampler(Retained<ProtocolObject<dyn MTLSamplerState>>),
}

#[derive(Clone)]
pub(crate) struct MetalBindGroupEntry {
    pub(crate) binding: u32,
    pub(crate) resource: MetalResolvedResource,
}

#[derive(Clone)]
pub(crate) struct MetalBindGroup {
    pub(crate) layout_fingerprint: [u8; 32],
    pub(crate) entries: Vec<MetalBindGroupEntry>,
    pub(crate) dynamic_ubos: Vec<DynamicUboSpec>,
    pub(crate) sampled_textures: Vec<TextureId>,
    pub(crate) ro_storage_buffers: Vec<BufferId>,
    pub(crate) rw_storage_buffers: Vec<BufferId>,
}

#[derive(Clone)]
pub(crate) struct MetalRenderPipeline {
    pub(crate) pso: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    pub(crate) depth_stencil: Option<Retained<ProtocolObject<dyn MTLDepthStencilState>>>,
    pub(crate) topology: PrimitiveTopology,
    pub(crate) slot_plan: MetalSlotPlan,
    pub(crate) root_constants_slot: Option<u32>,
    pub(crate) root_constants_bytes: u32,
    pub(crate) group_layout_fingerprints: Vec<[u8; 32]>,
    pub(crate) color_formats: Vec<TextureFormat>,
    pub(crate) depth_format: Option<TextureFormat>,
    pub(crate) vertex_buffer_count: usize,
    pub(crate) uses_dual_source_lcd: bool,
}

#[derive(Clone)]
pub(crate) struct MetalComputePipeline {
    pub(crate) pso: Retained<ProtocolObject<dyn MTLComputePipelineState>>,
    pub(crate) slot_plan: MetalSlotPlan,
    pub(crate) workgroup_size: [u32; 3],
    pub(crate) root_constants_slot: Option<u32>,
    pub(crate) root_constants_bytes: u32,
    pub(crate) group_layout_fingerprints: Vec<[u8; 32]>,
}

struct MetalDeviceState {
    buffers: HashMap<u64, MetalBufferEntry>,
    textures: HashMap<u64, MetalTextureEntry>,
    texture_views: HashMap<u64, MetalTextureViewEntry>,
    samplers: HashMap<u64, Retained<ProtocolObject<dyn MTLSamplerState>>>,
    bind_slot_layouts: HashMap<u64, MetalBindSlotLayout>,
    bind_groups: HashMap<u64, MetalBindGroup>,
    render_pipelines: HashMap<u64, MetalRenderPipeline>,
    compute_pipelines: HashMap<u64, MetalComputePipeline>,
    external_textures: HashMap<u64, (ExternalTextureHandle, ExternalTextureDesc)>,
    upload_ring_buffers: HashSet<u64>,
    retired_buffers: Vec<(u64, Retained<ProtocolObject<dyn MTLBuffer>>)>,
    retired_textures: Vec<(u64, Retained<ProtocolObject<dyn MTLTexture>>)>,
    transient_stats: TransientPoolStats,
    last_signaled_fence: u64,
}

struct MetalDeviceInner {
    epoch: DeviceEpoch,
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    shared_event: Retained<ProtocolObject<dyn MTLSharedEvent>>,
    default_depth_stencil: Option<Retained<ProtocolObject<dyn MTLDepthStencilState>>>,
    dummy_sizes_buffer: Retained<ProtocolObject<dyn MTLBuffer>>,
    binary_archive: Option<Retained<ProtocolObject<dyn MTLBinaryArchive>>>,
    archive_path: Option<PathBuf>,
    archive_key: PsoCacheKey,
    archive_dirty: AtomicBool,
    adapter_info: GpuAdapterInfo,
    capabilities: BackendCapabilities,
    max_buffer_size: u64,
    registry_id: u64,
    next_id: AtomicU64,
    queue_submit_lock: Mutex<()>,
    state: Mutex<MetalDeviceState>,
}

impl Drop for MetalDeviceInner {
    fn drop(&mut self) {
        if self.archive_dirty.load(Ordering::Acquire)
            && let (Some(arch), Some(path)) = (&self.binary_archive, &self.archive_path)
        {
            persist_binary_archive(arch, path, &self.archive_key);
        }
    }
}

/// 支持多句柄克隆共享与内部互斥同步的原生 macOS Metal 3/4 设备句柄。
#[derive(Clone)]
pub struct MetalDevice {
    inner: Arc<MetalDeviceInner>,
}

impl MetalDevice {
    fn new(_request: &DeviceRequest, options: &MetalDeviceOptions) -> Result<Self, GpuError> {
        let device = MTLCreateSystemDefaultDevice().ok_or(GpuError::NoAdapter)?;
        let queue = device
            .newCommandQueue()
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("MTLDevice::newCommandQueue returned nil"),
            })?;
        let shared_event = device.newSharedEvent().ok_or_else(|| GpuError::NoDevice {
            message: String::from("MTLDevice::newSharedEvent returned nil"),
        })?;
        let def_ds_desc = MTLDepthStencilDescriptor::new();
        def_ds_desc.setDepthCompareFunction(to_mtl_compare(CompareFunction::Always));
        def_ds_desc.setDepthWriteEnabled(false);
        let default_depth_stencil = device.newDepthStencilStateWithDescriptor(&def_ds_desc);
        let dummy_len = DUMMY_SIZES_BUFFER_MIN_BYTES.max(256) as usize;
        let dummy_sizes_buffer = device
            .newBufferWithLength_options(dummy_len, MTLResourceOptions::StorageModeShared)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("Metal dummy _mslBufferSizes alloc failed"),
            })?;
        {
            let ptr: NonNull<u8> = dummy_sizes_buffer.contents().cast();
            // SAFETY: 共享哑缓冲刚刚分配完成且长度 `dummy_len` 有效，归零初始化安全。
            unsafe {
                std::ptr::write_bytes(ptr.as_ptr(), 0, dummy_len);
            }
        }
        let max_buf_raw = device.maxBufferLength() as u64;
        let max_buffer_size = if max_buf_raw == 0 {
            256 * 1024 * 1024
        } else {
            max_buf_raw
        };
        let registry_id = device.registryID();
        let name = device.name().to_string();
        let is_low_power = device.isLowPower();
        let adapter_info = GpuAdapterInfo {
            name,
            backend: String::from("Metal"),
            device_type: if is_low_power {
                String::from("IntegratedGpu")
            } else {
                String::from("DiscreteGpu")
            },
            driver: String::from("Apple Metal"),
            driver_info: String::from("Metal 3/4"),
            fallback: false,
        };
        let archive_key = PsoCacheKey {
            adapter_luid: registry_id,
            vendor_id: 0x106B,
            device_id: (registry_id & 0xFFFF_FFFF) as u32,
            subsys_id: 0,
            revision: 0,
            driver_version: 0,
            shader_bundle_sha256: options.shader_bundle_sha256,
            root_sig_hash: [0u8; 32],
            pso_desc_hash: [0u8; 32],
            schema_version: METAL_ARCHIVE_SCHEMA_VERSION,
        };
        let (binary_archive, archive_path) = load_or_create_binary_archive(
            &device,
            options.archive_path.as_ref(),
            options.archive_policy,
            adapter_info.fallback,
            &archive_key,
        );
        let capabilities = BackendCapabilities {
            max_texture_dimension_2d: 16_384,
            max_texture_dimension_3d: 2_048,
            min_uniform_buffer_offset_alignment: 256,
            min_storage_buffer_offset_alignment: 4,
            max_root_constants_bytes: 128,
            r16_float_linear_filtering: true,
            dual_source_blending: true,
            compute_shaders: true,
            placed_heap_aliasing: true,
            color_space_support: ColorSpaceSupportFlags::LEGACY_SRGB8
                | ColorSpaceSupportFlags::LINEAR_EDR,
        };
        let epoch = DeviceEpoch::new(NEXT_METAL_EPOCH.fetch_add(1, Ordering::Relaxed))
            .expect("metal epoch non-zero");

        Ok(Self {
            inner: Arc::new(MetalDeviceInner {
                epoch,
                device,
                queue,
                shared_event,
                default_depth_stencil,
                dummy_sizes_buffer,
                binary_archive,
                archive_path,
                archive_key,
                archive_dirty: AtomicBool::new(false),
                adapter_info,
                capabilities,
                max_buffer_size,
                registry_id,
                next_id: AtomicU64::new(1),
                queue_submit_lock: Mutex::new(()),
                state: Mutex::new(MetalDeviceState {
                    buffers: HashMap::new(),
                    textures: HashMap::new(),
                    texture_views: HashMap::new(),
                    samplers: HashMap::new(),
                    bind_slot_layouts: HashMap::new(),
                    bind_groups: HashMap::new(),
                    render_pipelines: HashMap::new(),
                    compute_pipelines: HashMap::new(),
                    external_textures: HashMap::new(),
                    upload_ring_buffers: HashSet::new(),
                    retired_buffers: Vec::new(),
                    retired_textures: Vec::new(),
                    transient_stats: TransientPoolStats::default(),
                    last_signaled_fence: 0,
                }),
            }),
        })
    }

    fn alloc_raw_id(&self) -> u64 {
        self.inner.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn raw_device(&self) -> &ProtocolObject<dyn MTLDevice> {
        &self.inner.device
    }

    pub(crate) fn raw_queue(&self) -> &ProtocolObject<dyn MTLCommandQueue> {
        &self.inner.queue
    }

    pub(crate) fn lock_queue_submit(&self) -> MutexGuard<'_, ()> {
        self.inner
            .queue_submit_lock
            .lock()
            .expect("metal submit lock")
    }

    pub(crate) fn last_signaled_fence(&self) -> u64 {
        self.inner
            .state
            .lock()
            .expect("metal state lock")
            .last_signaled_fence
    }

    pub(crate) fn wait_fence_raw(&self, target: u64, timeout_ms: u32) -> Result<bool, GpuError> {
        if target == 0 {
            return Ok(true);
        }
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        loop {
            if self.inner.shared_event.signaledValue() >= target {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::yield_now();
        }
    }

    pub(crate) fn encode_signal_and_commit_locked(
        &self,
        _guard: &MutexGuard<'_, ()>,
        cb: &ProtocolObject<dyn MTLCommandBuffer>,
    ) -> Result<u64, GpuError> {
        let fence_val = {
            let mut st = self.inner.state.lock().expect("metal state lock");
            st.last_signaled_fence =
                st.last_signaled_fence
                    .checked_add(1)
                    .ok_or_else(|| GpuError::FenceFailed {
                        message: String::from("Metal shared event fence value overflow"),
                    })?;
            st.last_signaled_fence
        };
        let ev_base: &ProtocolObject<dyn MTLEvent> =
            ProtocolObject::from_ref(&*self.inner.shared_event);
        cb.encodeSignalEvent_value(ev_base, fence_val);
        cb.commit();
        Ok(fence_val)
    }

    pub(crate) fn retire_buffer_at_fence(
        &self,
        fence_val: u64,
        buf: Retained<ProtocolObject<dyn MTLBuffer>>,
    ) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.retired_buffers.push((fence_val, buf));
    }

    pub(crate) fn register_surface_frame_texture(
        &self,
        raw: Retained<ProtocolObject<dyn MTLTexture>>,
        size: Extent3d,
        format: TextureFormat,
    ) -> (TextureId, TextureViewId) {
        let tex_raw = self.alloc_raw_id();
        let view_raw = self.alloc_raw_id();
        let texture_id = TextureId::from_raw(tex_raw).expect("non-zero id");
        let view_id = TextureViewId::from_raw(view_raw).expect("non-zero id");
        let meta = ValidatedTexMeta {
            size,
            format,
            dimension: TextureDimension::D2,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST,
            mip_levels: 1,
        };
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.textures.insert(
            tex_raw,
            MetalTextureEntry {
                raw: raw.clone(),
                meta,
                is_surface_frame: true,
            },
        );
        st.texture_views.insert(
            view_raw,
            MetalTextureViewEntry {
                texture_id,
                raw,
                meta,
                base_mip_level: 0,
                mip_level_count: 1,
                is_surface_frame: true,
            },
        );
        (texture_id, view_id)
    }

    pub(crate) fn reclaim_retired_resources(&self) {
        let done = self.inner.shared_event.signaledValue();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.retired_buffers.retain(|(fv, _)| *fv > done);
        st.retired_textures.retain(|(fv, _)| *fv > done);
    }

    pub(crate) fn default_depth_stencil(
        &self,
    ) -> Option<&ProtocolObject<dyn MTLDepthStencilState>> {
        self.inner.default_depth_stencil.as_deref()
    }

    pub(crate) fn dummy_sizes_buffer(&self) -> &ProtocolObject<dyn MTLBuffer> {
        &self.inner.dummy_sizes_buffer
    }

    pub(crate) fn get_buffer_meta(
        &self,
        id: BufferId,
    ) -> Option<(Retained<ProtocolObject<dyn MTLBuffer>>, u64, BufferUsages)> {
        let st = self.inner.state.lock().expect("metal state lock");
        st.buffers
            .get(&id.raw())
            .map(|b| (b.raw.clone(), b.size, b.usage))
    }

    pub(crate) fn get_texture_meta(
        &self,
        id: TextureId,
    ) -> Option<(Retained<ProtocolObject<dyn MTLTexture>>, ValidatedTexMeta)> {
        let st = self.inner.state.lock().expect("metal state lock");
        st.textures.get(&id.raw()).map(|t| (t.raw.clone(), t.meta))
    }

    pub(crate) fn get_texture_view_meta(
        &self,
        id: TextureViewId,
    ) -> Option<(
        TextureId,
        Retained<ProtocolObject<dyn MTLTexture>>,
        ValidatedTexMeta,
        u32,
        u32,
    )> {
        let st = self.inner.state.lock().expect("metal state lock");
        let v = st.texture_views.get(&id.raw())?;
        // 拒绝游离视图（底层纹理句柄已从设备表销毁）。
        if !st.textures.contains_key(&v.texture_id.raw()) {
            return None;
        }
        Some((
            v.texture_id,
            v.raw.clone(),
            v.meta,
            v.base_mip_level,
            v.mip_level_count,
        ))
    }

    pub(crate) fn get_bind_group(&self, id: BindGroupId) -> Option<MetalBindGroup> {
        let st = self.inner.state.lock().expect("metal state lock");
        st.bind_groups.get(&id.raw()).cloned()
    }

    pub(crate) fn get_render_pipeline(&self, id: RenderPipelineId) -> Option<MetalRenderPipeline> {
        let st = self.inner.state.lock().expect("metal state lock");
        st.render_pipelines.get(&id.raw()).cloned()
    }

    pub(crate) fn get_compute_pipeline(
        &self,
        id: ComputePipelineId,
    ) -> Option<MetalComputePipeline> {
        let st = self.inner.state.lock().expect("metal state lock");
        st.compute_pipelines.get(&id.raw()).cloned()
    }
}

impl RenderDevice for MetalDevice {
    type Recorder = MetalCommandRecorder;
    type CommandBuffer = MetalCommandBuffer;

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
        validate_buffer_descriptor(desc, self.inner.max_buffer_size)?;
        let len = usize::try_from(desc.size).map_err(|_| GpuError::InvalidDescriptor {
            message: format!("Metal buffer size {} exceeds usize", desc.size),
        })?;
        let raw = self
            .inner
            .device
            .newBufferWithLength_options(len, MTLResourceOptions::StorageModeShared)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: format!("Metal buffer alloc failed for {} bytes", desc.size),
            })?;
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.buffers.insert(
            id,
            MetalBufferEntry {
                raw,
                size: desc.size,
                usage: desc.usage,
            },
        );
        Ok(BufferId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_buffer(&self, id: BufferId) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.upload_ring_buffers.remove(&id.raw());
        let fv = st.last_signaled_fence;
        if let Some(entry) = st.buffers.remove(&id.raw())
            && fv > 0
        {
            st.retired_buffers.push((fv, entry.raw));
        }
        drop(st);
        self.reclaim_retired_resources();
    }

    fn write_buffer(&self, buffer: BufferId, offset: u64, data: &[u8]) -> Result<(), GpuError> {
        let Some((raw, size, usage)) = self.get_buffer_meta(buffer) else {
            return Err(GpuError::InvalidDescriptor {
                message: format!("unknown Metal buffer {}", buffer.raw()),
            });
        };
        if validate_write_buffer(size, usage, offset, data.len())? {
            return Ok(());
        }
        {
            let _submit_guard = self.lock_queue_submit();
            let last_fence = self.last_signaled_fence();
            if last_fence > 0 && !self.wait_fence_raw(last_fence, 10_000)? {
                return Err(GpuError::FenceFailed {
                    message: String::from("Metal write_buffer fence wait timed out"),
                });
            }
            copy_bytes_to_shared_buffer(&raw, offset, data)?;
        }
        self.reclaim_retired_resources();
        Ok(())
    }

    fn stage_upload_slice(&self, alignment: u64, data: &[u8]) -> Result<UploadRingSlice, GpuError> {
        let alloc_size =
            validate_stage_upload_slice(alignment, data.len(), self.inner.max_buffer_size)?;
        let len = usize::try_from(alloc_size).map_err(|_| GpuError::InvalidDescriptor {
            message: format!("Metal upload slice size {alloc_size} exceeds usize"),
        })?;
        let raw = self
            .inner
            .device
            .newBufferWithLength_options(len, MTLResourceOptions::StorageModeShared)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: format!("Metal upload slice alloc failed for {len} bytes"),
            })?;
        if !data.is_empty() {
            copy_bytes_to_shared_buffer(&raw, 0, data)?;
        }
        if len > data.len() {
            let dst: NonNull<u8> = raw.contents().cast();
            // SAFETY: 新分配共享缓冲长度 `len >= data.len()`，将尾部填充字节清零安全。
            unsafe {
                std::ptr::write_bytes(dst.as_ptr().add(data.len()), 0, len - data.len());
            }
        }
        let id_raw = self.alloc_raw_id();
        let id = BufferId::from_raw(id_raw).expect("non-zero id");
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.buffers.insert(
            id_raw,
            MetalBufferEntry {
                raw,
                size: alloc_size,
                usage: BufferUsages::UNIFORM
                    | BufferUsages::VERTEX
                    | BufferUsages::INDEX
                    | BufferUsages::STORAGE
                    | BufferUsages::COPY_SRC
                    | BufferUsages::COPY_DST,
            },
        );
        st.upload_ring_buffers.insert(id_raw);
        Ok(UploadRingSlice {
            buffer: id,
            offset: 0,
            size: data.len() as u64,
        })
    }

    fn reset_upload_ring(&self) {
        let ids = {
            let mut st = self.inner.state.lock().expect("metal state lock");
            std::mem::take(&mut st.upload_ring_buffers)
        };
        for raw in ids {
            if let Some(id) = BufferId::from_raw(raw) {
                self.destroy_buffer(id);
            }
        }
    }

    fn create_texture(&self, desc: &TextureDescriptor<'_>) -> Result<TextureId, GpuError> {
        validate_texture_descriptor(
            desc,
            self.inner.capabilities.max_texture_dimension_2d,
            self.inner.capabilities.max_texture_dimension_3d,
        )?;
        let td = MTLTextureDescriptor::new();
        td.setTextureType(match desc.dimension {
            TextureDimension::D2 => MTLTextureType::Type2D,
            TextureDimension::D3 => MTLTextureType::Type3D,
        });
        // SAFETY: 宽高、深度与 mip 级别已通过 `validate_texture_descriptor` 全量校验。
        unsafe {
            td.setWidth(desc.size.width as usize);
            td.setHeight(desc.size.height as usize);
            if desc.dimension == TextureDimension::D3 {
                td.setDepth(desc.size.depth_or_array_layers as usize);
            }
            td.setMipmapLevelCount(desc.mip_level_count as usize);
        }
        td.setPixelFormat(to_mtl_pixel_format(desc.format));
        td.setUsage(to_mtl_texture_usage(desc.usage));
        // 统一使用 `Private` 存储模式，同时兼容 Apple Silicon、离散 GPU Mac 与 `CAMetalDrawable`。
        td.setStorageMode(MTLStorageMode::Private);
        let raw = self
            .inner
            .device
            .newTextureWithDescriptor(&td)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("Metal newTextureWithDescriptor returned nil"),
            })?;
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.textures.insert(
            id,
            MetalTextureEntry {
                raw,
                meta: ValidatedTexMeta {
                    size: desc.size,
                    format: desc.format,
                    dimension: desc.dimension,
                    usage: desc.usage,
                    mip_levels: desc.mip_level_count,
                },
                is_surface_frame: false,
            },
        );
        Ok(TextureId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_texture(&self, id: TextureId) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        let fv = st.last_signaled_fence;
        if let Some(entry) = st.textures.remove(&id.raw())
            && fv > 0
        {
            st.retired_textures.push((fv, entry.raw));
        }
        drop(st);
        self.reclaim_retired_resources();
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

    fn create_texture_view(
        &self,
        texture: TextureId,
        desc: &TextureViewDescriptor<'_>,
    ) -> Result<TextureViewId, GpuError> {
        let mut st = self.inner.state.lock().expect("metal state lock");
        let tex = st
            .textures
            .get(&texture.raw())
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Metal texture {}", texture.raw()),
            })?;
        let (format, view_dim, base_mip_level, mip_level_count) =
            validate_texture_view_descriptor(&tex.meta, desc)?;
        let raw = if base_mip_level > 0 || mip_level_count < tex.meta.mip_levels {
            let mtl_type = match view_dim {
                TextureDimension::D2 => MTLTextureType::Type2D,
                TextureDimension::D3 => MTLTextureType::Type3D,
            };
            let level_range = NSRange::new(base_mip_level as usize, mip_level_count as usize);
            let slice_range = NSRange::new(0, 1);
            // SAFETY: `validate_texture_view_descriptor` 已验证同格式/同维度且 `base_mip_level + mip_level_count <= mip_levels`。
            unsafe {
                tex.raw
                    .newTextureViewWithPixelFormat_textureType_levels_slices(
                        to_mtl_pixel_format(format),
                        mtl_type,
                        level_range,
                        slice_range,
                    )
            }
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("Metal newTextureViewWithPixelFormat returned nil"),
            })?
        } else {
            tex.raw.clone()
        };
        let meta = tex.meta;
        let is_surface_frame = tex.is_surface_frame;
        let id = self.alloc_raw_id();
        st.texture_views.insert(
            id,
            MetalTextureViewEntry {
                texture_id: texture,
                raw,
                meta,
                base_mip_level,
                mip_level_count,
                is_surface_frame,
            },
        );
        Ok(TextureViewId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_texture_view(&self, id: TextureViewId) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.texture_views.remove(&id.raw());
    }

    fn texture_view_info(&self, id: TextureViewId) -> Option<(TextureFormat, u32, u32)> {
        let st = self.inner.state.lock().expect("metal state lock");
        let view = st.texture_views.get(&id.raw())?;
        let tex = st.textures.get(&view.texture_id.raw())?;
        let ext = mip_extent(&tex.meta, view.base_mip_level);
        Some((tex.meta.format, ext.width, ext.height))
    }

    fn texture_view_mip_levels(&self, id: TextureViewId) -> Option<u32> {
        let st = self.inner.state.lock().expect("metal state lock");
        let view = st.texture_views.get(&id.raw())?;
        if !st.textures.contains_key(&view.texture_id.raw()) {
            return None;
        }
        Some(view.mip_level_count)
    }

    fn create_sampler(&self, desc: &SamplerDescriptor<'_>) -> Result<SamplerId, GpuError> {
        let sd = MTLSamplerDescriptor::new();
        sd.setSAddressMode(to_mtl_address_mode(desc.address_mode_u));
        sd.setTAddressMode(to_mtl_address_mode(desc.address_mode_v));
        sd.setRAddressMode(to_mtl_address_mode(desc.address_mode_w));
        sd.setMinFilter(to_mtl_filter(desc.min_filter));
        sd.setMagFilter(to_mtl_filter(desc.mag_filter));
        sd.setMipFilter(to_mtl_mip_filter(desc.mipmap_filter));
        let raw = self
            .inner
            .device
            .newSamplerStateWithDescriptor(&sd)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("Metal newSamplerStateWithDescriptor returned nil"),
            })?;
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.samplers.insert(id, raw);
        Ok(SamplerId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_sampler(&self, id: SamplerId) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.samplers.remove(&id.raw());
    }

    fn create_bind_slot_layout(
        &self,
        desc: &StaticBindLayoutDescriptor<'_>,
    ) -> Result<BindSlotLayoutId, GpuError> {
        let (entries, fingerprint) = canonicalize_bind_slot_layout(desc.entries)?;
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.bind_slot_layouts.insert(
            id,
            MetalBindSlotLayout {
                entries,
                fingerprint,
            },
        );
        Ok(BindSlotLayoutId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_bind_slot_layout(&self, id: BindSlotLayoutId) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.bind_slot_layouts.remove(&id.raw());
    }

    fn create_bind_group(&self, desc: &BindGroupDescriptor<'_>) -> Result<BindGroupId, GpuError> {
        let mut st = self.inner.state.lock().expect("metal state lock");
        let layout = st
            .bind_slot_layouts
            .get(&desc.layout.raw())
            .cloned()
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Metal bind slot layout {}", desc.layout.raw()),
            })?;
        if desc.entries.len() != layout.entries.len() {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Metal bind group entry count {} != layout count {}",
                    desc.entries.len(),
                    layout.entries.len()
                ),
            });
        }
        let mut seen = BTreeSet::new();
        let mut entries = Vec::with_capacity(desc.entries.len());
        let mut dynamic_ubos = Vec::new();
        let mut sampled_textures = Vec::new();
        let mut ro_storage_buffers = Vec::new();
        let mut rw_storage_buffers = Vec::new();

        for &BindSlotEntry { binding, resource } in desc.entries {
            if !seen.insert(binding) {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("duplicate Metal bind group binding {binding}"),
                });
            }
            let slot_spec = layout
                .entries
                .iter()
                .find(|e| e.binding == binding)
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("binding {binding} absent from Metal layout"),
                })?;
            let resolved = match (slot_spec.kind, resource) {
                (
                    BindingSlotKind::UniformBuffer {
                        dynamic_offset,
                        min_size,
                    },
                    BindSlotResource::Buffer {
                        buffer,
                        offset,
                        size,
                    },
                ) => {
                    let b = st.buffers.get(&buffer.raw()).ok_or_else(|| {
                        GpuError::InvalidDescriptor {
                            message: format!("unknown Metal uniform buffer {}", buffer.raw()),
                        }
                    })?;
                    let range = validate_buffer_binding(
                        b.size,
                        b.usage,
                        BufferUsages::UNIFORM,
                        BufferBindingLimits {
                            offset_align: 256,
                            min_size,
                            max_range: None,
                        },
                        offset,
                        size,
                    )?;
                    if dynamic_offset {
                        dynamic_ubos.push(DynamicUboSpec {
                            binding,
                            base_offset: offset,
                            window_size: range,
                            buffer_size: b.size,
                        });
                    }
                    MetalResolvedResource::Buffer {
                        raw: b.raw.clone(),
                        offset,
                        is_dynamic_uniform: dynamic_offset,
                    }
                }
                (
                    BindingSlotKind::ReadOnlyStorageBuffer { min_size }
                    | BindingSlotKind::StorageBuffer { min_size },
                    BindSlotResource::Buffer {
                        buffer,
                        offset,
                        size,
                    },
                ) => {
                    let b = st.buffers.get(&buffer.raw()).ok_or_else(|| {
                        GpuError::InvalidDescriptor {
                            message: format!("unknown Metal storage buffer {}", buffer.raw()),
                        }
                    })?;
                    let _ = validate_buffer_binding(
                        b.size,
                        b.usage,
                        BufferUsages::STORAGE,
                        BufferBindingLimits {
                            offset_align: 4,
                            min_size,
                            max_range: None,
                        },
                        offset,
                        size,
                    )?;
                    if matches!(slot_spec.kind, BindingSlotKind::StorageBuffer { .. }) {
                        rw_storage_buffers.push(buffer);
                    } else {
                        ro_storage_buffers.push(buffer);
                    }
                    MetalResolvedResource::Buffer {
                        raw: b.raw.clone(),
                        offset,
                        is_dynamic_uniform: false,
                    }
                }
                (
                    BindingSlotKind::Texture2d { .. } | BindingSlotKind::Texture3d { .. },
                    BindSlotResource::TextureView(view_id),
                ) => {
                    let v = st.texture_views.get(&view_id.raw()).ok_or_else(|| {
                        GpuError::InvalidDescriptor {
                            message: format!("unknown Metal texture view {}", view_id.raw()),
                        }
                    })?;
                    // 拒绝游离视图（底层纹理句柄已销毁）。
                    let tex = st.textures.get(&v.texture_id.raw()).ok_or_else(|| {
                        GpuError::InvalidDescriptor {
                            message: format!(
                                "Metal texture view {} references destroyed texture",
                                view_id.raw()
                            ),
                        }
                    })?;
                    if !tex.meta.usage.contains(TextureUsages::TEXTURE_BINDING) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Metal texture {} lacks TEXTURE_BINDING usage",
                                v.texture_id.raw()
                            ),
                        });
                    }
                    let expected_dim = match slot_spec.kind {
                        BindingSlotKind::Texture3d { .. } => TextureDimension::D3,
                        _ => TextureDimension::D2,
                    };
                    if tex.meta.dimension != expected_dim {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Metal binding {binding} dimension {:?} != expected {expected_dim:?}",
                                tex.meta.dimension
                            ),
                        });
                    }
                    sampled_textures.push(v.texture_id);
                    MetalResolvedResource::Texture(v.raw.clone())
                }
                (BindingSlotKind::Sampler, BindSlotResource::Sampler(samp_id)) => {
                    let samp = st.samplers.get(&samp_id.raw()).ok_or_else(|| {
                        GpuError::InvalidDescriptor {
                            message: format!("unknown Metal sampler {}", samp_id.raw()),
                        }
                    })?;
                    MetalResolvedResource::Sampler(samp.clone())
                }
                _ => {
                    return Err(GpuError::InvalidDescriptor {
                        message: format!(
                            "Metal bind group resource kind mismatch at binding {binding}"
                        ),
                    });
                }
            };
            entries.push(MetalBindGroupEntry {
                binding,
                resource: resolved,
            });
        }
        entries.sort_by_key(|e| e.binding);
        dynamic_ubos.sort_by_key(|u| u.binding);
        let id = self.alloc_raw_id();
        st.bind_groups.insert(
            id,
            MetalBindGroup {
                layout_fingerprint: layout.fingerprint,
                entries,
                dynamic_ubos,
                sampled_textures,
                ro_storage_buffers,
                rw_storage_buffers,
            },
        );
        Ok(BindGroupId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_bind_group(&self, id: BindGroupId) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.bind_groups.remove(&id.raw());
    }

    fn create_render_pipeline(
        &self,
        desc: &RenderPipelineDescriptor<'_>,
    ) -> Result<RenderPipelineId, GpuError> {
        let uses_dual_source_lcd = validate_render_pipeline_common(
            desc,
            &RenderPipelineLimits {
                max_bind_groups: 8,
                max_root_constants_bytes: 128,
                max_color_targets: 8,
                max_vertex_buffers: MAX_MSL_VERTEX_BUFFER_SLOTS as usize,
                max_vertex_stride: 16_384,
                max_vertex_location: 31,
                max_vertex_attr_offset: u64::from(u32::MAX),
                dual_source_blending: true,
            },
        )?;
        let library = compile_metal_library(&self.inner.device, desc.shader.source)?;
        let vs_name = desc.shader.vertex_entry.unwrap_or("vs_main");
        let vs_fn = library
            .newFunctionWithName(&NSString::from_str(vs_name))
            .ok_or_else(|| GpuError::ShaderBundleInvalid {
                message: format!("Metal vertex entry `{vs_name}` not found"),
            })?;
        let fs_fn = if let Some(fs_name) = desc.shader.fragment_entry {
            Some(
                library
                    .newFunctionWithName(&NSString::from_str(fs_name))
                    .ok_or_else(|| GpuError::ShaderBundleInvalid {
                        message: format!("Metal fragment entry `{fs_name}` not found"),
                    })?,
            )
        } else {
            None
        };

        let rpd = MTLRenderPipelineDescriptor::new();
        rpd.setVertexFunction(Some(&vs_fn));
        if let Some(ref fs) = fs_fn {
            rpd.setFragmentFunction(Some(fs));
        }

        if !desc.vertex_buffers.is_empty() {
            let vd = MTLVertexDescriptor::new();
            for (slot_idx, vb) in desc.vertex_buffers.iter().enumerate() {
                let mtl_slot = map_vertex_buffer_slot(slot_idx as u32)? as usize;
                // SAFETY: `mtl_slot` 处于 `20..30` 合法顶点布局索引范围。
                let layout_desc = unsafe { vd.layouts().objectAtIndexedSubscript(mtl_slot) };
                if vb.array_stride == 0 {
                    let max_end = vb
                        .attributes
                        .iter()
                        .map(|a| a.offset.saturating_add(a.format.byte_size()))
                        .max()
                        .unwrap_or(0);
                    let const_stride = max_end
                        .checked_next_multiple_of(4)
                        .unwrap_or(u64::MAX)
                        .max(4);
                    if const_stride > 16_384 {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Metal zero-stride vertex layout span {const_stride} exceeds 16384"
                            ),
                        });
                    }
                    layout_desc.setStepFunction(MTLVertexStepFunction::Constant);
                    // SAFETY: Metal 常量步进顶点布局要求 `stepFunction = Constant`、`stepRate = 0` 且 4B 对齐非零步幅。
                    unsafe {
                        layout_desc.setStepRate(0);
                        layout_desc.setStride(const_stride as usize);
                    }
                } else {
                    // SAFETY: 顶点步幅已校验为 4 字节对齐且 `<= 16384`。
                    unsafe {
                        layout_desc.setStride(vb.array_stride as usize);
                    }
                    layout_desc.setStepFunction(to_mtl_step_function(vb.step_mode));
                }
                for attr in vb.attributes {
                    // SAFETY: `attr.shader_location < 31` 已由 `validate_render_pipeline_common` 校验。
                    let ad = unsafe {
                        vd.attributes()
                            .objectAtIndexedSubscript(attr.shader_location as usize)
                    };
                    ad.setFormat(to_mtl_vertex_format(attr.format));
                    // SAFETY: 绑定到已映射的顶点缓冲槽与字节偏移。
                    unsafe {
                        ad.setBufferIndex(mtl_slot);
                        ad.setOffset(attr.offset as usize);
                    }
                }
            }
            rpd.setVertexDescriptor(Some(&vd));
        }

        for (i, ct) in desc.color_targets.iter().enumerate() {
            // SAFETY: `desc.color_targets.len() <= 8` 已校验，索引在颜色附件数组界内。
            let ca = unsafe { rpd.colorAttachments().objectAtIndexedSubscript(i) };
            ca.setPixelFormat(to_mtl_pixel_format(ct.format));
            ca.setWriteMask(to_mtl_color_write(ct.write_mask));
            if let Some(bs) = ct.blend.to_blend_state() {
                ca.setBlendingEnabled(true);
                ca.setRgbBlendOperation(to_mtl_blend_op(bs.color.operation));
                ca.setSourceRGBBlendFactor(to_mtl_blend_factor(bs.color.src_factor));
                ca.setDestinationRGBBlendFactor(to_mtl_blend_factor(bs.color.dst_factor));
                ca.setAlphaBlendOperation(to_mtl_blend_op(bs.alpha.operation));
                ca.setSourceAlphaBlendFactor(to_mtl_blend_factor(bs.alpha.src_factor));
                ca.setDestinationAlphaBlendFactor(to_mtl_blend_factor(bs.alpha.dst_factor));
            }
        }

        let depth_stencil = if let Some(ds) = desc.depth_stencil {
            rpd.setDepthAttachmentPixelFormat(to_mtl_pixel_format(ds.format));
            let dsd = MTLDepthStencilDescriptor::new();
            dsd.setDepthCompareFunction(to_mtl_compare(ds.depth_compare));
            dsd.setDepthWriteEnabled(ds.depth_write_enabled);
            self.inner.device.newDepthStencilStateWithDescriptor(&dsd)
        } else {
            None
        };

        let (slot_plan, group_layout_fingerprints) = {
            let st = self.inner.state.lock().expect("metal state lock");
            let mut groups: Vec<&[StaticBindSlotEntry]> =
                Vec::with_capacity(desc.bind_slot_layouts.len());
            let mut fps = Vec::with_capacity(desc.bind_slot_layouts.len());
            for id in desc.bind_slot_layouts {
                let l = st.bind_slot_layouts.get(&id.raw()).ok_or_else(|| {
                    GpuError::InvalidDescriptor {
                        message: format!("unknown Metal layout {}", id.raw()),
                    }
                })?;
                groups.push(&l.entries);
                fps.push(l.fingerprint);
            }
            (build_metal_slot_plan(&groups)?, fps)
        };
        let root_constants_slot = if desc.root_constants_bytes > 0 {
            let next_slot = slot_plan.buffer_slots.len() as u32;
            if next_slot >= MAX_MSL_RESOURCE_BUFFER_SLOTS {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from("Metal buffer slots exhausted for root constants"),
                });
            }
            Some(next_slot)
        } else {
            None
        };

        if let Some(ref arch) = self.inner.binary_archive {
            let arr = NSArray::from_retained_slice(std::slice::from_ref(arch));
            rpd.setBinaryArchives(Some(&arr));
            if arch
                .addRenderPipelineFunctionsWithDescriptor_error(&rpd)
                .is_ok()
            {
                self.inner.archive_dirty.store(true, Ordering::Release);
            }
        }
        let pso = self
            .inner
            .device
            .newRenderPipelineStateWithDescriptor_error(&rpd)
            .map_err(|e| GpuError::Validation {
                message: format!("Metal render PSO creation failed: {e}"),
            })?;
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.render_pipelines.insert(
            id,
            MetalRenderPipeline {
                pso,
                depth_stencil,
                topology: desc.topology,
                slot_plan,
                root_constants_slot,
                root_constants_bytes: desc.root_constants_bytes,
                group_layout_fingerprints,
                color_formats: desc.color_targets.iter().map(|c| c.format).collect(),
                depth_format: desc.depth_stencil.map(|d| d.format),
                vertex_buffer_count: desc.vertex_buffers.len(),
                uses_dual_source_lcd,
            },
        );
        Ok(RenderPipelineId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_render_pipeline(&self, id: RenderPipelineId) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.render_pipelines.remove(&id.raw());
    }

    fn create_compute_pipeline(
        &self,
        desc: &ComputePipelineDescriptor<'_>,
    ) -> Result<ComputePipelineId, GpuError> {
        validate_compute_pipeline_common(desc, 8, 128)?;
        let library = compile_metal_library(&self.inner.device, desc.shader.source)?;
        let cs_name = desc.shader.compute_entry.unwrap_or("cs_main");
        let cs_fn = library
            .newFunctionWithName(&NSString::from_str(cs_name))
            .ok_or_else(|| GpuError::ShaderBundleInvalid {
                message: format!("Metal compute entry `{cs_name}` not found"),
            })?;
        let (slot_plan, group_layout_fingerprints) = {
            let st = self.inner.state.lock().expect("metal state lock");
            let mut groups: Vec<&[StaticBindSlotEntry]> =
                Vec::with_capacity(desc.bind_slot_layouts.len());
            let mut fps = Vec::with_capacity(desc.bind_slot_layouts.len());
            for id in desc.bind_slot_layouts {
                let l = st.bind_slot_layouts.get(&id.raw()).ok_or_else(|| {
                    GpuError::InvalidDescriptor {
                        message: format!("unknown Metal layout {}", id.raw()),
                    }
                })?;
                groups.push(&l.entries);
                fps.push(l.fingerprint);
            }
            (build_metal_slot_plan(&groups)?, fps)
        };
        let root_constants_slot = if desc.root_constants_bytes > 0 {
            let next_slot = slot_plan.buffer_slots.len() as u32;
            if next_slot >= MAX_MSL_RESOURCE_BUFFER_SLOTS {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from(
                        "Metal compute buffer slots exhausted for root constants",
                    ),
                });
            }
            Some(next_slot)
        } else {
            None
        };
        let cpd = MTLComputePipelineDescriptor::new();
        cpd.setComputeFunction(Some(&cs_fn));
        if let Some(ref arch) = self.inner.binary_archive {
            let arr = NSArray::from_retained_slice(std::slice::from_ref(arch));
            cpd.setBinaryArchives(Some(&arr));
            if arch
                .addComputePipelineFunctionsWithDescriptor_error(&cpd)
                .is_ok()
            {
                self.inner.archive_dirty.store(true, Ordering::Release);
            }
        }
        let pso = self
            .inner
            .device
            .newComputePipelineStateWithDescriptor_options_reflection_error(
                &cpd,
                MTLPipelineOption::None,
                None,
            )
            .map_err(|e| GpuError::Validation {
                message: format!("Metal compute PSO creation failed: {e}"),
            })?;
        let max_tg = (pso.maxTotalThreadsPerThreadgroup() as u32).max(1);
        let wg_x = 64u32.min(max_tg);
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.compute_pipelines.insert(
            id,
            MetalComputePipeline {
                pso,
                slot_plan,
                workgroup_size: [wg_x, 1, 1],
                root_constants_slot,
                root_constants_bytes: desc.root_constants_bytes,
                group_layout_fingerprints,
            },
        );
        Ok(ComputePipelineId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_compute_pipeline(&self, id: ComputePipelineId) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.compute_pipelines.remove(&id.raw());
    }

    fn acquire_transient_texture(
        &self,
        _role: TransientResourceRole,
        desc: &TextureDescriptor<'_>,
    ) -> Result<(TextureId, TextureViewId), GpuError> {
        let tex = self.create_texture(desc)?;
        let view = match self.create_texture_view(tex, &TextureViewDescriptor::default()) {
            Ok(v) => v,
            Err(err) => {
                self.destroy_texture(tex);
                return Err(err);
            }
        };
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.transient_stats.active_textures = st.transient_stats.active_textures.saturating_add(1);
        Ok((tex, view))
    }

    fn release_transient_texture(&self, texture: TextureId, view: TextureViewId) {
        self.destroy_texture_view(view);
        self.destroy_texture(texture);
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.transient_stats.active_textures = st.transient_stats.active_textures.saturating_sub(1);
    }

    fn transient_pool_stats(&self) -> TransientPoolStats {
        self.inner
            .state
            .lock()
            .expect("metal state lock")
            .transient_stats
    }

    fn register_external_texture(
        &self,
        desc: ExternalTextureDesc,
    ) -> Result<ExternalTextureHandle, GpuError> {
        if desc.width == 0 || desc.height == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("external texture dimensions must be > 0"),
            });
        }
        let id = self.alloc_raw_id();
        let handle = ExternalTextureHandle::new(id, 1, self.inner.epoch).expect("non-zero id");
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.external_textures.insert(id, (handle, desc));
        Ok(handle)
    }

    fn unregister_external_texture(&self, handle: ExternalTextureHandle) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.external_textures.remove(&handle.id());
    }

    fn is_external_texture_valid(&self, handle: ExternalTextureHandle) -> bool {
        if handle.epoch() != self.inner.epoch {
            return false;
        }
        let st = self.inner.state.lock().expect("metal state lock");
        st.external_textures
            .get(&handle.id())
            .is_some_and(|(h, _)| *h == handle)
    }

    fn create_command_recorder(&self, _label: Option<&str>) -> Self::Recorder {
        let cb = self.inner.queue.commandBuffer();
        MetalCommandRecorder::new(self.clone(), cb)
    }

    fn finish_recorder(&self, recorder: Self::Recorder) -> Self::CommandBuffer {
        recorder.finish()
    }

    fn submit(&self, command_buffer: Self::CommandBuffer) -> Result<(), GpuError> {
        let cb = command_buffer.cmd_buf?;
        {
            let guard = self.lock_queue_submit();
            let _ = self.encode_signal_and_commit_locked(&guard, &cb)?;
        }
        self.reclaim_retired_resources();
        Ok(())
    }

    fn readback_texture(
        &self,
        texture: TextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, GpuError> {
        self.readback_texture_impl(texture, extent, format)
    }

    fn readback_buffer(
        &self,
        buffer: BufferId,
        offset: u64,
        size: u64,
    ) -> Result<Vec<u8>, GpuError> {
        self.readback_buffer_impl(buffer, offset, size)
    }

    fn signal_and_wait_fence(&self, timeout_ms: u32) -> Result<bool, GpuError> {
        let cb = self
            .inner
            .queue
            .commandBuffer()
            .ok_or_else(|| GpuError::FenceFailed {
                message: String::from("Metal fence commandBuffer nil"),
            })?;
        let target = {
            let guard = self.lock_queue_submit();
            self.encode_signal_and_commit_locked(&guard, &cb)?
        };
        let done = self.wait_fence(target, timeout_ms)?;
        if done {
            self.reclaim_retired_resources();
        }
        Ok(done)
    }

    fn wait_fence(&self, target: u64, timeout_ms: u32) -> Result<bool, GpuError> {
        if target == 0 {
            return Ok(true);
        }
        if self.last_signaled_fence() < target {
            return Ok(false);
        }
        let done = self.wait_fence_raw(target, timeout_ms)?;
        if done {
            self.reclaim_retired_resources();
        }
        Ok(done)
    }

    fn adapter_luid(&self) -> Option<u64> {
        Some(self.inner.registry_id)
    }

    fn live_resource_counts(&self) -> LiveResourceCounts {
        let st = self.inner.state.lock().expect("metal state lock");
        let buffers = st
            .buffers
            .keys()
            .filter(|k| !st.upload_ring_buffers.contains(*k))
            .count();
        let textures = st.textures.values().filter(|t| !t.is_surface_frame).count();
        let texture_views = st
            .texture_views
            .values()
            .filter(|v| !v.is_surface_frame)
            .count();
        LiveResourceCounts {
            buffers,
            textures,
            texture_views,
            samplers: st.samplers.len(),
            bind_slot_layouts: st.bind_slot_layouts.len(),
            bind_groups: st.bind_groups.len(),
            render_pipelines: st.render_pipelines.len(),
            compute_pipelines: st.compute_pipelines.len(),
            external_textures: st.external_textures.len(),
        }
    }
}
