//! Apple Metal 3/4 原生设备、管线、`MTLBinaryArchive` 与 `CAMetalLayer` 表面实现（`#[cfg(target_os = "macos")]`）。

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSArray, NSString};
use objc2_metal::{
    MTLBinaryArchive, MTLBlitCommandEncoder, MTLBuffer, MTLCommandBuffer, MTLCommandBufferStatus,
    MTLCommandEncoder, MTLCommandQueue, MTLComputePipelineDescriptor, MTLComputePipelineState,
    MTLCreateSystemDefaultDevice, MTLDepthStencilDescriptor, MTLDepthStencilState, MTLDevice,
    MTLEvent, MTLOrigin, MTLPipelineOption, MTLRenderPipelineDescriptor, MTLRenderPipelineState,
    MTLResourceOptions, MTLSamplerDescriptor, MTLSamplerState, MTLSharedEvent, MTLSize,
    MTLStorageMode, MTLTexture, MTLTextureDescriptor, MTLTextureType, MTLVertexDescriptor,
};
use zenui_gpu::{
    BackendCapabilities, BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId,
    BindSlotResource, BindingSlotKind, BufferDescriptor, BufferId, BufferUsages,
    ColorSpaceSupportFlags, ComputePipelineDescriptor, ComputePipelineId, DeviceEpoch,
    DeviceRequest, Extent3d, ExternalTextureDesc, ExternalTextureHandle, GpuAdapterInfo, GpuError,
    LiveResourceCounts, PrimitiveTopology, PsoCacheKey, PsoCachePolicy, ReadbackPixels,
    RenderBackend, RenderDevice, RenderPipelineDescriptor, RenderPipelineId, SamplerDescriptor,
    SamplerId, StaticBindLayoutDescriptor, StaticBindSlotEntry, TextureCopyOrigin,
    TextureDataLayout, TextureDescriptor, TextureDimension, TextureFormat, TextureId,
    TextureUsages, TextureViewDescriptor, TextureViewId, TransientPoolStats, TransientResourceRole,
    UploadRingSlice,
};

use crate::abi::{
    DUMMY_SIZES_BUFFER_MIN_BYTES, MAX_MSL_RESOURCE_BUFFER_SLOTS, MAX_MSL_VERTEX_BUFFER_SLOTS,
    MetalSlotPlan, build_metal_slot_plan, map_vertex_buffer_slot,
};
use crate::archive::METAL_ARCHIVE_SCHEMA_VERSION;
use crate::native_conv::{
    to_mtl_address_mode, to_mtl_blend_factor, to_mtl_blend_op, to_mtl_color_write, to_mtl_compare,
    to_mtl_filter, to_mtl_mip_filter, to_mtl_pixel_format, to_mtl_step_function,
    to_mtl_texture_usage, to_mtl_vertex_format, validate_metal_texture_readback,
    validate_metal_texture_write,
};
use crate::native_recorder::{
    MetalCommandBuffer, MetalCommandRecorder, copy_bytes_to_shared_buffer,
};
use crate::native_surface::{
    compile_metal_library, load_or_create_binary_archive, persist_binary_archive,
};

static NEXT_METAL_EPOCH: AtomicU64 = AtomicU64::new(1);

/// 创建原生 [`MetalDevice`] 的可选参数。
#[derive(Clone, Debug)]
pub struct MetalDeviceOptions {
    /// 磁盘 `MTLBinaryArchive` 缓存策略。
    pub archive_policy: PsoCachePolicy,
    /// 可选磁盘缓存路径。
    pub archive_path: Option<PathBuf>,
    /// 离线着色器总包 SHA-256。
    pub shader_bundle_sha256: [u8; 32],
}

impl Default for MetalDeviceOptions {
    fn default() -> Self {
        Self {
            archive_policy: PsoCachePolicy::default(),
            archive_path: None,
            shader_bundle_sha256: [0u8; 32],
        }
    }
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

#[derive(Clone)]
pub(crate) struct MetalBindSlotLayout {
    entries: Vec<StaticBindSlotEntry>,
}

#[derive(Clone)]
pub(crate) struct MetalBindGroupEntry {
    pub(crate) binding: u32,
    pub(crate) is_dynamic_uniform: bool,
    pub(crate) resource: BindSlotResource,
}

#[derive(Clone)]
pub(crate) struct MetalBindGroup {
    pub(crate) entries: Vec<MetalBindGroupEntry>,
}

#[derive(Clone)]
pub(crate) struct MetalRenderPipeline {
    pub(crate) pso: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    pub(crate) depth_stencil: Option<Retained<ProtocolObject<dyn MTLDepthStencilState>>>,
    pub(crate) topology: PrimitiveTopology,
    pub(crate) slot_plan: MetalSlotPlan,
    pub(crate) root_constants_slot: Option<u32>,
    pub(crate) root_constants_bytes: u32,
}

#[derive(Clone)]
pub(crate) struct MetalComputePipeline {
    pub(crate) pso: Retained<ProtocolObject<dyn MTLComputePipelineState>>,
    pub(crate) slot_plan: MetalSlotPlan,
    pub(crate) workgroup_size: [u32; 3],
    pub(crate) root_constants_slot: Option<u32>,
    pub(crate) root_constants_bytes: u32,
}

struct MetalBufferEntry {
    raw: Retained<ProtocolObject<dyn MTLBuffer>>,
    size: u64,
    usage: BufferUsages,
}

struct MetalTextureEntry {
    raw: Retained<ProtocolObject<dyn MTLTexture>>,
    size: Extent3d,
    format: TextureFormat,
    dimension: TextureDimension,
    usage: TextureUsages,
    mip_level_count: u32,
    is_surface_frame: bool,
}

struct MetalTextureViewEntry {
    texture_id: TextureId,
    raw: Retained<ProtocolObject<dyn MTLTexture>>,
    is_surface_frame: bool,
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
    upload_ring_buffers: Vec<BufferId>,
    retired_buffers: Vec<(u64, Retained<ProtocolObject<dyn MTLBuffer>>)>,
    transient_stats: TransientPoolStats,
    last_signaled_fence: u64,
}

struct MetalDeviceInner {
    epoch: DeviceEpoch,
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    shared_event: Option<Retained<ProtocolObject<dyn MTLSharedEvent>>>,
    dummy_sizes_buffer: Retained<ProtocolObject<dyn MTLBuffer>>,
    binary_archive: Option<Retained<ProtocolObject<dyn MTLBinaryArchive>>>,
    archive_path: Option<PathBuf>,
    archive_key: PsoCacheKey,
    archive_dirty: AtomicBool,
    adapter_info: GpuAdapterInfo,
    capabilities: BackendCapabilities,
    registry_id: u64,
    next_id: AtomicU64,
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

/// 线程安全共享的原生 Apple Metal 设备句柄。
#[derive(Clone)]
pub struct MetalDevice {
    inner: Arc<MetalDeviceInner>,
}

// SAFETY: `MTLDevice`、`MTLCommandQueue`、`MTLSharedEvent` 与只读哑缓冲均为 Metal 线程安全对象，
// 可变句柄表全部受 `Mutex<MetalDeviceState>` 保护。
unsafe impl Send for MetalDevice {}
// SAFETY: 同上，内部共享状态均具备互斥同步与只读不变量。
unsafe impl Sync for MetalDevice {}

impl MetalDevice {
    fn new(_request: &DeviceRequest, options: &MetalDeviceOptions) -> Result<Self, GpuError> {
        let device = MTLCreateSystemDefaultDevice().ok_or(GpuError::NoAdapter)?;
        let queue = device
            .newCommandQueue()
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("MTLDevice::newCommandQueue returned nil"),
            })?;
        let shared_event = device.newSharedEvent();
        let dummy_len = DUMMY_SIZES_BUFFER_MIN_BYTES.max(256) as usize;
        let dummy_sizes_buffer = device
            .newBufferWithLength_options(dummy_len, MTLResourceOptions::StorageModeShared)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("failed to allocate Metal dummy _mslBufferSizes buffer"),
            })?;
        // 零填充设备期 `_mslBufferSizes` 哑缓冲（256 B 覆盖全部 `0..20` 资源缓冲槽位）。
        let zero_dummy = vec![0u8; dummy_len];
        copy_bytes_to_shared_buffer(&dummy_sizes_buffer, 0, &zero_dummy)?;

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
            min_storage_buffer_offset_alignment: 256,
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
                dummy_sizes_buffer,
                binary_archive,
                archive_path,
                archive_key,
                archive_dirty: AtomicBool::new(false),
                adapter_info,
                capabilities,
                registry_id,
                next_id: AtomicU64::new(1),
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
                    upload_ring_buffers: Vec::new(),
                    retired_buffers: Vec::new(),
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
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.textures.insert(
            tex_raw,
            MetalTextureEntry {
                raw: raw.clone(),
                size,
                format,
                dimension: TextureDimension::D2,
                usage: TextureUsages::RENDER_ATTACHMENT,
                mip_level_count: 1,
                is_surface_frame: true,
            },
        );
        st.texture_views.insert(
            view_raw,
            MetalTextureViewEntry {
                texture_id,
                raw,
                is_surface_frame: true,
            },
        );
        (texture_id, view_id)
    }

    pub(crate) fn reclaim_retired_buffers(&self) {
        let Some(ref ev) = self.inner.shared_event else {
            return;
        };
        let done = ev.signaledValue();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.retired_buffers.retain(|(fv, _)| *fv > done);
    }

    pub(crate) fn dummy_sizes_buffer(&self) -> &ProtocolObject<dyn MTLBuffer> {
        &self.inner.dummy_sizes_buffer
    }

    pub(crate) fn get_buffer(
        &self,
        id: BufferId,
    ) -> Option<Retained<ProtocolObject<dyn MTLBuffer>>> {
        let st = self.inner.state.lock().expect("metal state lock");
        st.buffers.get(&id.raw()).map(|b| b.raw.clone())
    }

    pub(crate) fn get_texture(
        &self,
        id: TextureId,
    ) -> Option<Retained<ProtocolObject<dyn MTLTexture>>> {
        let st = self.inner.state.lock().expect("metal state lock");
        st.textures.get(&id.raw()).map(|t| t.raw.clone())
    }

    pub(crate) fn get_texture_for_view(
        &self,
        id: TextureViewId,
    ) -> Option<Retained<ProtocolObject<dyn MTLTexture>>> {
        let st = self.inner.state.lock().expect("metal state lock");
        st.texture_views.get(&id.raw()).map(|v| v.raw.clone())
    }

    pub(crate) fn get_sampler(
        &self,
        id: SamplerId,
    ) -> Option<Retained<ProtocolObject<dyn MTLSamplerState>>> {
        let st = self.inner.state.lock().expect("metal state lock");
        st.samplers.get(&id.raw()).cloned()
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
        if desc.size == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("Metal buffer size must be > 0"),
            });
        }
        let raw = self
            .inner
            .device
            .newBufferWithLength_options(desc.size as usize, MTLResourceOptions::StorageModeShared)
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
        let fv = st.last_signaled_fence;
        if let Some(entry) = st.buffers.remove(&id.raw())
            && fv > 0
        {
            st.retired_buffers.push((fv, entry.raw));
        }
        drop(st);
        self.reclaim_retired_buffers();
    }

    fn write_buffer(&self, buffer: BufferId, offset: u64, data: &[u8]) -> Result<(), GpuError> {
        let (raw, last_fence) = {
            let st = self.inner.state.lock().expect("metal state lock");
            let e = st
                .buffers
                .get(&buffer.raw())
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("unknown Metal buffer {}", buffer.raw()),
                })?;
            if !e.usage.contains(BufferUsages::COPY_DST)
                && !e.usage.contains(BufferUsages::MAP_WRITE)
            {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from("Metal write_buffer target lacks COPY_DST/MAP_WRITE"),
                });
            }
            (e.raw.clone(), st.last_signaled_fence)
        };
        if last_fence > 0 && !self.wait_fence(last_fence, 10_000)? {
            return Err(GpuError::FenceFailed {
                message: String::from("Metal write_buffer fence wait timed out"),
            });
        }
        copy_bytes_to_shared_buffer(&raw, offset, data)
    }

    fn stage_upload_slice(&self, alignment: u64, data: &[u8]) -> Result<UploadRingSlice, GpuError> {
        let align = alignment.max(4);
        let size = (data.len() as u64).max(align);
        let id = self.create_buffer(&BufferDescriptor {
            label: Some("zenui metal upload slice"),
            size,
            usage: BufferUsages::UNIFORM
                | BufferUsages::VERTEX
                | BufferUsages::INDEX
                | BufferUsages::STORAGE
                | BufferUsages::COPY_SRC
                | BufferUsages::COPY_DST,
        })?;
        if !data.is_empty() {
            let raw = self.get_buffer(id).expect("fresh staging buffer");
            copy_bytes_to_shared_buffer(&raw, 0, data)?;
        }
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.upload_ring_buffers.push(id);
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
        for id in ids {
            self.destroy_buffer(id);
        }
    }

    fn create_texture(&self, desc: &TextureDescriptor<'_>) -> Result<TextureId, GpuError> {
        if desc.size.width == 0 || desc.size.height == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("Metal texture dimensions must be > 0"),
            });
        }
        let td = MTLTextureDescriptor::new();
        td.setTextureType(match desc.dimension {
            TextureDimension::D2 => MTLTextureType::Type2D,
            TextureDimension::D3 => MTLTextureType::Type3D,
        });
        // SAFETY: 宽高与 mip 级别已校验 > 0。
        unsafe {
            td.setWidth(desc.size.width as usize);
            td.setHeight(desc.size.height as usize);
            if desc.dimension == TextureDimension::D3 {
                td.setDepth(desc.size.depth_or_array_layers.max(1) as usize);
            }
            td.setMipmapLevelCount(desc.mip_level_count.max(1) as usize);
        }
        td.setPixelFormat(to_mtl_pixel_format(desc.format));
        td.setUsage(to_mtl_texture_usage(desc.usage));
        td.setStorageMode(if desc.format.is_depth() {
            MTLStorageMode::Private
        } else {
            MTLStorageMode::Shared
        });
        let mip_level_count = desc.mip_level_count.max(1);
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
                size: desc.size,
                format: desc.format,
                dimension: desc.dimension,
                usage: desc.usage,
                mip_level_count,
                is_surface_frame: false,
            },
        );
        Ok(TextureId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_texture(&self, id: TextureId) {
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.textures.remove(&id.raw());
    }

    fn write_texture_region(
        &self,
        dst: TextureCopyOrigin,
        data: &[u8],
        layout: TextureDataLayout,
        extent: Extent3d,
    ) -> Result<(), GpuError> {
        let (tex, size, format, dimension, usage, mip_level_count) = {
            let st = self.inner.state.lock().expect("metal state lock");
            let e =
                st.textures
                    .get(&dst.texture.raw())
                    .ok_or_else(|| GpuError::InvalidDescriptor {
                        message: format!("unknown Metal texture {}", dst.texture.raw()),
                    })?;
            (
                e.raw.clone(),
                e.size,
                e.format,
                e.dimension,
                e.usage,
                e.mip_level_count,
            )
        };
        let (bpr, bpi, start) = validate_metal_texture_write(
            size,
            format,
            dimension,
            usage,
            mip_level_count,
            dst,
            data.len(),
            layout,
            extent,
        )?;
        let region = objc2_metal::MTLRegion {
            origin: MTLOrigin {
                x: dst.origin.x as usize,
                y: dst.origin.y as usize,
                z: dst.origin.z as usize,
            },
            size: MTLSize {
                width: extent.width as usize,
                height: extent.height as usize,
                depth: extent.depth_or_array_layers as usize,
            },
        };
        let ptr = NonNull::new(data[start..].as_ptr() as *mut std::ffi::c_void)
            .expect("slice ptr non-null");
        // SAFETY: `validate_metal_texture_write` 已验证 `tex` 非深度且具备 `COPY_DST`、
        // `mip_level < mip_level_count`、`origin + extent` 落在 mip 维度内，且 `data[start..]`
        // 至少包含 `(depth-1)*bpi + (height-1)*bpr + width*bpp` 有效可读字节。
        unsafe {
            tex.replaceRegion_mipmapLevel_slice_withBytes_bytesPerRow_bytesPerImage(
                region,
                dst.mip_level as usize,
                0,
                ptr,
                bpr,
                bpi,
            );
        }
        Ok(())
    }

    fn create_texture_view(
        &self,
        texture: TextureId,
        _desc: &TextureViewDescriptor<'_>,
    ) -> Result<TextureViewId, GpuError> {
        let mut st = self.inner.state.lock().expect("metal state lock");
        let tex = st
            .textures
            .get(&texture.raw())
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Metal texture {}", texture.raw()),
            })?;
        let raw = tex.raw.clone();
        let is_surface_frame = tex.is_surface_frame;
        let id = self.alloc_raw_id();
        st.texture_views.insert(
            id,
            MetalTextureViewEntry {
                texture_id: texture,
                raw,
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
        Some((tex.format, tex.size.width, tex.size.height))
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
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.bind_slot_layouts.insert(
            id,
            MetalBindSlotLayout {
                entries: desc.entries.to_vec(),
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
            let is_dynamic_uniform = match (slot_spec.kind, resource) {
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
                    let span = size.unwrap_or_else(|| b.size.saturating_sub(offset));
                    if !b.usage.contains(BufferUsages::UNIFORM)
                        || span < min_size
                        || offset.checked_add(span).is_none_or(|e| e > b.size)
                    {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from("invalid Metal uniform buffer binding"),
                        });
                    }
                    dynamic_offset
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
                    let span = size.unwrap_or_else(|| b.size.saturating_sub(offset));
                    if !b.usage.contains(BufferUsages::STORAGE)
                        || span < min_size
                        || offset.checked_add(span).is_none_or(|e| e > b.size)
                    {
                        return Err(GpuError::InvalidDescriptor {
                            message: String::from("invalid Metal storage buffer binding"),
                        });
                    }
                    false
                }
                (
                    BindingSlotKind::Texture2d { .. } | BindingSlotKind::Texture3d { .. },
                    BindSlotResource::TextureView(view_id),
                ) => {
                    if !st.texture_views.contains_key(&view_id.raw()) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!("unknown Metal texture view {}", view_id.raw()),
                        });
                    }
                    false
                }
                (BindingSlotKind::Sampler, BindSlotResource::Sampler(samp_id)) => {
                    if !st.samplers.contains_key(&samp_id.raw()) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!("unknown Metal sampler {}", samp_id.raw()),
                        });
                    }
                    false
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
                is_dynamic_uniform,
                resource,
            });
        }
        entries.sort_by_key(|e| e.binding);
        let id = self.alloc_raw_id();
        st.bind_groups.insert(id, MetalBindGroup { entries });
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
        if desc.color_targets.len() > 8 {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Metal render pipeline color_targets count {} > 8",
                    desc.color_targets.len()
                ),
            });
        }
        if desc.vertex_buffers.len() > MAX_MSL_VERTEX_BUFFER_SLOTS as usize {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Metal render pipeline vertex_buffers count {} > {MAX_MSL_VERTEX_BUFFER_SLOTS}",
                    desc.vertex_buffers.len()
                ),
            });
        }
        if desc.root_constants_bytes > 128 {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Metal root_constants_bytes {} > 128",
                    desc.root_constants_bytes
                ),
            });
        }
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
                // SAFETY: 顶点步幅由描述符提供。
                unsafe {
                    layout_desc.setStride(vb.array_stride as usize);
                }
                layout_desc.setStepFunction(to_mtl_step_function(vb.step_mode));
                for attr in vb.attributes {
                    if attr.shader_location >= 31 {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Metal vertex attribute location {} >= 31",
                                attr.shader_location
                            ),
                        });
                    }
                    // SAFETY: `attr.shader_location < 31` 已校验在 Metal 顶点属性数组边界内。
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

        let slot_plan = {
            let st = self.inner.state.lock().expect("metal state lock");
            let mut groups: Vec<&[StaticBindSlotEntry]> =
                Vec::with_capacity(desc.bind_slot_layouts.len());
            for id in desc.bind_slot_layouts {
                let l = st.bind_slot_layouts.get(&id.raw()).ok_or_else(|| {
                    GpuError::InvalidDescriptor {
                        message: format!("unknown Metal layout {}", id.raw()),
                    }
                })?;
                groups.push(&l.entries);
            }
            build_metal_slot_plan(&groups)?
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
        if desc.root_constants_bytes > 128 {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Metal compute root_constants_bytes {} > 128",
                    desc.root_constants_bytes
                ),
            });
        }
        let library = compile_metal_library(&self.inner.device, desc.shader.source)?;
        let cs_name = desc.shader.compute_entry.unwrap_or("cs_main");
        let cs_fn = library
            .newFunctionWithName(&NSString::from_str(cs_name))
            .ok_or_else(|| GpuError::ShaderBundleInvalid {
                message: format!("Metal compute entry `{cs_name}` not found"),
            })?;
        let slot_plan = {
            let st = self.inner.state.lock().expect("metal state lock");
            let mut groups: Vec<&[StaticBindSlotEntry]> =
                Vec::with_capacity(desc.bind_slot_layouts.len());
            for id in desc.bind_slot_layouts {
                let l = st.bind_slot_layouts.get(&id.raw()).ok_or_else(|| {
                    GpuError::InvalidDescriptor {
                        message: format!("unknown Metal layout {}", id.raw()),
                    }
                })?;
                groups.push(&l.entries);
            }
            build_metal_slot_plan(&groups)?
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
        let fence_val = {
            let mut st = self.inner.state.lock().expect("metal state lock");
            st.last_signaled_fence = st.last_signaled_fence.wrapping_add(1);
            st.last_signaled_fence
        };
        if let Some(ref ev) = self.inner.shared_event {
            let ev_base: &ProtocolObject<dyn MTLEvent> =
                objc2::runtime::ProtocolObject::from_ref(&**ev);
            cb.encodeSignalEvent_value(ev_base, fence_val);
        }
        cb.commit();
        self.reclaim_retired_buffers();
        Ok(())
    }

    fn readback_texture(
        &self,
        texture: TextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, GpuError> {
        let (tex, tex_size, tex_format, tex_dim, tex_usage) = {
            let st = self.inner.state.lock().expect("metal state lock");
            let e = st
                .textures
                .get(&texture.raw())
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("unknown Metal texture {}", texture.raw()),
                })?;
            (e.raw.clone(), e.size, e.format, e.dimension, e.usage)
        };
        let (bytes_per_row, total) = validate_metal_texture_readback(
            tex_size, tex_format, tex_dim, tex_usage, extent, format,
        )?;
        let rb = self
            .inner
            .device
            .newBufferWithLength_options(total.max(4), MTLResourceOptions::StorageModeShared)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("Metal readback staging buffer alloc failed"),
            })?;
        let cb = self
            .inner
            .queue
            .commandBuffer()
            .ok_or_else(|| GpuError::ReadbackFailed {
                message: String::from("Metal readback commandBuffer nil"),
            })?;
        let blit = cb
            .blitCommandEncoder()
            .ok_or_else(|| GpuError::ReadbackFailed {
                message: String::from("Metal readback blitCommandEncoder nil"),
            })?;
        // SAFETY: `validate_metal_texture_readback` 已校验源纹理与目标共享缓冲格式、范围和字节长度。
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                &tex,
                0,
                0,
                MTLOrigin { x: 0, y: 0, z: 0 },
                MTLSize {
                    width: extent.width as usize,
                    height: extent.height as usize,
                    depth: 1,
                },
                &rb,
                0,
                bytes_per_row as usize,
                total,
            );
        }
        blit.endEncoding();
        cb.commit();
        cb.waitUntilCompleted();
        if cb.status() == MTLCommandBufferStatus::Error {
            return Err(GpuError::ReadbackFailed {
                message: String::from("Metal readback_texture command buffer failed"),
            });
        }
        let mut bytes = vec![0u8; total];
        if total > 0 {
            let src: NonNull<u8> = rb.contents().cast();
            // SAFETY: `waitUntilCompleted` 已完成且状态无错误，读回共享缓冲字节安全。
            unsafe {
                std::ptr::copy_nonoverlapping(src.as_ptr(), bytes.as_mut_ptr(), total);
            }
        }
        Ok(ReadbackPixels {
            bytes,
            bytes_per_row,
            width: extent.width,
            height: extent.height,
            format,
        })
    }

    fn readback_buffer(
        &self,
        buffer: BufferId,
        offset: u64,
        size: u64,
    ) -> Result<Vec<u8>, GpuError> {
        let (buf, buf_size, usage) = {
            let st = self.inner.state.lock().expect("metal state lock");
            let e = st
                .buffers
                .get(&buffer.raw())
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("unknown Metal buffer {}", buffer.raw()),
                })?;
            (e.raw.clone(), e.size, e.usage)
        };
        if !usage.contains(BufferUsages::COPY_SRC)
            || !offset.is_multiple_of(4)
            || !size.is_multiple_of(4)
            || offset.checked_add(size).is_none_or(|e| e > buf_size)
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!("invalid Metal readback_buffer slice {offset}..+{size}"),
            });
        }
        let byte_len = usize::try_from(size).map_err(|_| GpuError::InvalidDescriptor {
            message: format!("Metal readback_buffer size {size} exceeds usize"),
        })?;
        if byte_len == 0 {
            return Ok(Vec::new());
        }
        if !self.signal_and_wait_fence(10_000)? {
            return Err(GpuError::ReadbackFailed {
                message: String::from("Metal readback_buffer fence wait timed out"),
            });
        }
        let mut out = vec![0u8; byte_len];
        let src: NonNull<u8> = buf.contents().cast();
        // SAFETY: 设备围栏已完成且 `offset..offset+size <= buf_size`，从共享缓冲拷贝安全。
        unsafe {
            std::ptr::copy_nonoverlapping(
                src.as_ptr().add(offset as usize),
                out.as_mut_ptr(),
                byte_len,
            );
        }
        Ok(out)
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
            let mut st = self.inner.state.lock().expect("metal state lock");
            st.last_signaled_fence = st.last_signaled_fence.wrapping_add(1);
            st.last_signaled_fence
        };
        if let Some(ref ev) = self.inner.shared_event {
            let ev_base: &ProtocolObject<dyn MTLEvent> =
                objc2::runtime::ProtocolObject::from_ref(&**ev);
            cb.encodeSignalEvent_value(ev_base, target);
            cb.commit();
            let done = self.wait_fence(target, timeout_ms)?;
            if done {
                self.reclaim_retired_buffers();
            }
            return Ok(done);
        }
        cb.commit();
        cb.waitUntilCompleted();
        if cb.status() == MTLCommandBufferStatus::Error {
            return Err(GpuError::FenceFailed {
                message: String::from("Metal fence commandBuffer completed with error"),
            });
        }
        Ok(true)
    }

    fn wait_fence(&self, target: u64, timeout_ms: u32) -> Result<bool, GpuError> {
        if target == 0 {
            return Ok(true);
        }
        let signaled = self
            .inner
            .state
            .lock()
            .expect("metal state lock")
            .last_signaled_fence;
        if signaled < target {
            return Ok(false);
        }
        let Some(ref ev) = self.inner.shared_event else {
            return Err(GpuError::FenceFailed {
                message: String::from("MTLSharedEvent unavailable on this device"),
            });
        };
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        loop {
            if ev.signaledValue() >= target {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::yield_now();
        }
    }

    fn adapter_luid(&self) -> Option<u64> {
        Some(self.inner.registry_id)
    }

    fn live_resource_counts(&self) -> LiveResourceCounts {
        let st = self.inner.state.lock().expect("metal state lock");
        let buffers = st
            .buffers
            .len()
            .saturating_sub(st.upload_ring_buffers.len());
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
