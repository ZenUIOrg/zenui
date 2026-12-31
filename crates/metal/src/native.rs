//! Apple Metal 3/4 原生设备、管线、`MTLBinaryArchive` 与 `CAMetalLayer` 表面实现（`#[cfg(target_os = "macos")]`）。

use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dispatch2::DispatchData;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceExtendedLinearSRGB, kCGColorSpaceSRGB};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBinaryArchive, MTLBinaryArchiveDescriptor, MTLBlitCommandEncoder, MTLBuffer,
    MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue, MTLCompileOptions,
    MTLComputePipelineState, MTLCreateSystemDefaultDevice, MTLDepthStencilDescriptor,
    MTLDepthStencilState, MTLDevice, MTLDrawable, MTLEvent, MTLLanguageVersion, MTLLibrary,
    MTLOrigin, MTLRenderPipelineDescriptor, MTLRenderPipelineState, MTLResourceOptions,
    MTLSamplerDescriptor, MTLSamplerState, MTLSharedEvent, MTLSize, MTLStorageMode, MTLTexture,
    MTLTextureDescriptor, MTLTextureType, MTLVertexDescriptor,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use zenui_gpu::{
    AcquireOutcome, BackendCapabilities, BindGroupDescriptor, BindGroupId, BindSlotEntry,
    BindSlotLayoutId, BindSlotResource, BufferDescriptor, BufferId, BufferUsages, ColorSpace,
    ColorSpaceSupportFlags, ComputePipelineDescriptor, ComputePipelineId, DeviceEpoch,
    DeviceRequest, Extent3d, ExternalTextureDesc, ExternalTextureHandle, GpuAdapterInfo, GpuError,
    LiveResourceCounts, PresentParams, PrimitiveTopology, PsoCachePolicy, ReadbackPixels,
    RenderBackend, RenderDevice, RenderPipelineDescriptor, RenderPipelineId, RenderSurface,
    SamplerDescriptor, SamplerId, ShaderSourcePayload, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, SurfaceConfig, TextureCopyOrigin, TextureDataLayout, TextureDescriptor,
    TextureDimension, TextureFormat, TextureId, TextureUsages, TextureViewDescriptor,
    TextureViewId, TransientPoolStats, TransientResourceRole, UploadRingSlice,
};

use crate::abi::{
    DUMMY_SIZES_BUFFER_MIN_BYTES, MetalSlotPlan, build_metal_slot_plan, map_vertex_buffer_slot,
    validate_metallib_container, validate_msl_source,
};
use crate::color::{CG_COLOR_SPACE_EXTENDED_LINEAR_SRGB, resolve_metal_layer_color_config};
use crate::native_conv::{
    to_mtl_address_mode, to_mtl_blend_factor, to_mtl_blend_op, to_mtl_color_write, to_mtl_compare,
    to_mtl_filter, to_mtl_mip_filter, to_mtl_pixel_format, to_mtl_step_function,
    to_mtl_texture_usage, to_mtl_vertex_format,
};
use crate::native_recorder::{
    MetalCommandBuffer, MetalCommandRecorder, copy_bytes_to_shared_buffer,
};
use crate::present_state::MetalSurfacePresentTracker;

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
}

#[derive(Clone)]
pub(crate) struct MetalComputePipeline {
    pub(crate) pso: Retained<ProtocolObject<dyn MTLComputePipelineState>>,
    pub(crate) slot_plan: MetalSlotPlan,
    pub(crate) workgroup_size: [u32; 3],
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
    transient_stats: TransientPoolStats,
    last_signaled_fence: u64,
}

struct MetalDeviceInner {
    epoch: DeviceEpoch,
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    shared_event: Option<Retained<ProtocolObject<dyn MTLSharedEvent>>>,
    dummy_sizes_buffer: Retained<ProtocolObject<dyn MTLBuffer>>,
    _binary_archive: Option<Retained<ProtocolObject<dyn MTLBinaryArchive>>>,
    adapter_info: GpuAdapterInfo,
    capabilities: BackendCapabilities,
    registry_id: u64,
    next_id: AtomicU64,
    state: Mutex<MetalDeviceState>,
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
        let dummy_sizes_buffer = device
            .newBufferWithLength_options(
                DUMMY_SIZES_BUFFER_MIN_BYTES as usize,
                MTLResourceOptions::StorageModeShared,
            )
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("failed to allocate Metal dummy _mslBufferSizes buffer"),
            })?;
        // 零填充设备期 `_mslBufferSizes` 哑缓冲。
        copy_bytes_to_shared_buffer(
            &dummy_sizes_buffer,
            0,
            &[0u8; DUMMY_SIZES_BUFFER_MIN_BYTES as usize],
        )?;

        let binary_archive = if options.archive_path.is_some()
            && crate::archive::should_use_disk_archive(options.archive_policy, false)
        {
            let desc = MTLBinaryArchiveDescriptor::new();
            device.newBinaryArchiveWithDescriptor_error(&desc).ok()
        } else {
            None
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
                _binary_archive: binary_archive,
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
                    transient_stats: TransientPoolStats::default(),
                    last_signaled_fence: 0,
                }),
            }),
        })
    }

    fn alloc_raw_id(&self) -> u64 {
        self.inner.next_id.fetch_add(1, Ordering::Relaxed)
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

    fn compile_library(
        &self,
        source: ShaderSourcePayload<'_>,
    ) -> Result<Retained<ProtocolObject<dyn MTLLibrary>>, GpuError> {
        match source {
            ShaderSourcePayload::Msl(src) => self.compile_msl_str(src),
            ShaderSourcePayload::Metallib(bytes) => {
                validate_metallib_container(bytes)?;
                let data = DispatchData::from_bytes(bytes);
                self.inner
                    .device
                    .newLibraryWithData_error(&data)
                    .map_err(|e| GpuError::ShaderBundleInvalid {
                        message: format!("Metal newLibraryWithData failed: {e}"),
                    })
            }
            ShaderSourcePayload::Aot(aot) => {
                let Some(msl) = aot.msl else {
                    return Err(GpuError::ShaderBundleInvalid {
                        message: format!("AOT shader `{}` missing MSL payload", aot.name),
                    });
                };
                self.compile_msl_str(msl)
            }
            _ => Err(GpuError::ShaderBundleInvalid {
                message: String::from("Metal backend requires MSL, Metallib, or Aot payload"),
            }),
        }
    }

    fn compile_msl_str(
        &self,
        src: &str,
    ) -> Result<Retained<ProtocolObject<dyn MTLLibrary>>, GpuError> {
        validate_msl_source(src)?;
        let opts = MTLCompileOptions::new();
        opts.setLanguageVersion(MTLLanguageVersion::Version2_3);
        let ns = NSString::from_str(src);
        self.inner
            .device
            .newLibraryWithSource_options_error(&ns, Some(&opts))
            .map_err(|e| GpuError::ShaderBundleInvalid {
                message: format!("Metal MSL compilation failed: {e}"),
            })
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
        st.buffers.remove(&id.raw());
    }

    fn write_buffer(&self, buffer: BufferId, offset: u64, data: &[u8]) -> Result<(), GpuError> {
        let raw = self
            .get_buffer(buffer)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Metal buffer {}", buffer.raw()),
            })?;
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
                | BufferUsages::COPY_SRC,
        })?;
        if !data.is_empty() {
            self.write_buffer(id, 0, data)?;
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
        td.setStorageMode(MTLStorageMode::Shared);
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
        let tex = self
            .get_texture(dst.texture)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Metal texture {}", dst.texture.raw()),
            })?;
        if extent.width == 0 || extent.height == 0 || data.is_empty() {
            return Ok(());
        }
        let bpr = layout.bytes_per_row as usize;
        let bpi = layout
            .rows_per_image
            .map_or(0, |r| (r as usize).saturating_mul(bpr));
        let start = layout.offset as usize;
        if start >= data.len() {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("write_texture_region offset out of bounds"),
            });
        }
        let region = objc2_metal::MTLRegion {
            origin: MTLOrigin {
                x: dst.origin.x as usize,
                y: dst.origin.y as usize,
                z: dst.origin.z as usize,
            },
            size: MTLSize {
                width: extent.width as usize,
                height: extent.height as usize,
                depth: extent.depth_or_array_layers.max(1) as usize,
            },
        };
        let ptr = NonNull::new(data[start..].as_ptr() as *mut std::ffi::c_void)
            .expect("slice ptr non-null");
        // SAFETY: `tex` 为共享纹理且 `data[start..]` 有效。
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
        let mut entries = Vec::with_capacity(desc.entries.len());
        for &BindSlotEntry { binding, resource } in desc.entries {
            let is_dynamic_uniform = layout.entries.iter().any(|e| {
                e.binding == binding
                    && matches!(
                        e.kind,
                        zenui_gpu::BindingSlotKind::UniformBuffer {
                            dynamic_offset: true,
                            ..
                        }
                    )
            });
            entries.push(MetalBindGroupEntry {
                binding,
                is_dynamic_uniform,
                resource,
            });
        }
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
        let library = self.compile_library(desc.shader.source)?;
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
                    // SAFETY: 属性位置索引有效。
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
            // SAFETY: 颜色附件下标有效。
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
        let library = self.compile_library(desc.shader.source)?;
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
        let pso = self
            .inner
            .device
            .newComputePipelineStateWithFunction_error(&cs_fn)
            .map_err(|e| GpuError::Validation {
                message: format!("Metal compute PSO creation failed: {e}"),
            })?;
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("metal state lock");
        st.compute_pipelines.insert(
            id,
            MetalComputePipeline {
                pso,
                slot_plan,
                workgroup_size: [64, 1, 1],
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
        let view = self.create_texture_view(tex, &TextureViewDescriptor::default())?;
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
        Ok(())
    }

    fn readback_texture(
        &self,
        texture: TextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, GpuError> {
        let tex = self
            .get_texture(texture)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Metal texture {}", texture.raw()),
            })?;
        let bpp = format.bytes_per_pixel();
        let bytes_per_row = extent.width.saturating_mul(bpp).next_multiple_of(256);
        let total = (bytes_per_row as usize).saturating_mul(extent.height as usize);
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
        // SAFETY: 源纹理与目标共享缓冲尺寸已按 `bytes_per_row * height` 分配。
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
        let mut bytes = vec![0u8; total];
        if total > 0 {
            let src: NonNull<u8> = rb.contents().cast();
            // SAFETY: `waitUntilCompleted` 已完成，读回共享缓冲字节安全。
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
            || offset.checked_add(size).is_none_or(|e| e > buf_size)
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!("invalid Metal readback_buffer slice {offset}..+{size}"),
            });
        }
        if size == 0 {
            return Ok(Vec::new());
        }
        let _ = self.signal_and_wait_fence(10_000)?;
        let mut out = vec![0u8; size as usize];
        let src: NonNull<u8> = buf.contents().cast();
        // SAFETY: 设备围栏已完成且 `offset..offset+size <= buf_size`，从共享缓冲拷贝安全。
        unsafe {
            std::ptr::copy_nonoverlapping(
                src.as_ptr().add(offset as usize),
                out.as_mut_ptr(),
                size as usize,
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
        }
        cb.commit();
        cb.waitUntilCompleted();
        let _ = timeout_ms;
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

/// 单帧获取到的 CoreAnimation `CAMetalDrawable` 句柄。
pub struct MetalFrameHandle {
    drawable: Retained<ProtocolObject<dyn CAMetalDrawable>>,
    texture_id: TextureId,
    view_id: TextureViewId,
}

/// 绑定至 `CAMetalLayer` 的原生 macOS 呈现表面。
pub struct MetalSurface {
    device: MetalDevice,
    layer: Retained<CAMetalLayer>,
    config: SurfaceConfig,
    tracker: MetalSurfacePresentTracker,
}

impl MetalSurface {
    /// 接管已创建的 `CAMetalLayer` 并按 [`SurfaceConfig`] 配置色彩空间与 EDR 属性。
    pub fn from_layer(
        device: &MetalDevice,
        layer: Retained<CAMetalLayer>,
        config: SurfaceConfig,
    ) -> Result<Self, GpuError> {
        let mut surface = Self {
            device: device.clone(),
            layer,
            config,
            tracker: MetalSurfacePresentTracker::new(config.width, config.height, 3),
        };
        surface.configure(device, config)?;
        Ok(surface)
    }
}

impl RenderSurface<MetalDevice> for MetalSurface {
    type Frame = MetalFrameHandle;

    fn config(&self) -> &SurfaceConfig {
        &self.config
    }

    fn configure(&mut self, device: &MetalDevice, config: SurfaceConfig) -> Result<(), GpuError> {
        self.device = device.clone();
        let resolved = resolve_metal_layer_color_config(&config);
        self.layer.setDevice(Some(&device.inner.device));
        self.layer
            .setPixelFormat(to_mtl_pixel_format(resolved.format));
        self.layer.setDrawableSize(CGSize {
            width: f64::from(config.width.max(1)),
            height: f64::from(config.height.max(1)),
        });
        self.layer
            .setWantsExtendedDynamicRangeContent(resolved.wants_edr);
        // SAFETY: CoreGraphics 全局色彩空间名常量为静态只读符号，创建后立即交由 `CAMetalLayer` 持有。
        let cg_name = unsafe {
            if resolved.cg_color_space_name == CG_COLOR_SPACE_EXTENDED_LINEAR_SRGB {
                kCGColorSpaceExtendedLinearSRGB
            } else {
                kCGColorSpaceSRGB
            }
        };
        if let Some(cs) = CGColorSpace::with_name(Some(cg_name)) {
            self.layer.setColorspace(Some(&cs));
        }
        self.config = config;
        self.tracker
            .reset_on_reconfigure(config.width, config.height);
        Ok(())
    }

    fn acquire_next_frame(&mut self) -> AcquireOutcome<Self::Frame> {
        let Some(drawable) = self.layer.nextDrawable() else {
            return AcquireOutcome::Timeout;
        };
        let tex = drawable.texture();
        let tex_raw = self.device.alloc_raw_id();
        let view_raw = self.device.alloc_raw_id();
        let texture_id = TextureId::from_raw(tex_raw).expect("non-zero id");
        let view_id = TextureViewId::from_raw(view_raw).expect("non-zero id");
        let resolved = resolve_metal_layer_color_config(&self.config);
        {
            let mut st = self.device.inner.state.lock().expect("metal state lock");
            st.textures.insert(
                tex_raw,
                MetalTextureEntry {
                    raw: tex.clone(),
                    size: Extent3d::d2(self.config.width.max(1), self.config.height.max(1)),
                    format: resolved.format,
                    dimension: TextureDimension::D2,
                    usage: TextureUsages::RENDER_ATTACHMENT,
                    is_surface_frame: true,
                },
            );
            st.texture_views.insert(
                view_raw,
                MetalTextureViewEntry {
                    texture_id,
                    raw: tex,
                    is_surface_frame: true,
                },
            );
        }
        AcquireOutcome::Ok(MetalFrameHandle {
            drawable,
            texture_id,
            view_id,
        })
    }

    fn frame_handles(&self, frame: &Self::Frame) -> (TextureId, TextureViewId) {
        (frame.texture_id, frame.view_id)
    }

    fn present(&mut self, frame: Self::Frame, _params: PresentParams<'_>) -> Result<(), GpuError> {
        let cb = self
            .device
            .inner
            .queue
            .commandBuffer()
            .ok_or_else(|| GpuError::Validation {
                message: String::from("Metal present commandBuffer nil"),
            })?;
        let base_drawable: &ProtocolObject<dyn MTLDrawable> =
            ProtocolObject::from_ref(&*frame.drawable);
        cb.presentDrawable(base_drawable);
        cb.commit();
        self.device.destroy_texture_view(frame.view_id);
        self.device.destroy_texture(frame.texture_id);
        self.tracker.commit_presented(true);
        Ok(())
    }

    fn supports_color_space(&self, color_space: ColorSpace) -> bool {
        matches!(color_space, ColorSpace::LegacySrgb8 | ColorSpace::LinearEdr)
    }
}
