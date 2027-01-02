//! `zenui-gpu` 完整 10 契约的薄 `wgpu` 过渡适配器（`#![forbid(unsafe_code)]`）。
//!
//! 实现 [`zenui_gpu::RenderBackend`]、[`zenui_gpu::RenderDevice`] 与 [`zenui_gpu::RenderSurface`]，
//! 与 [`super::wgpu_recorder`] 及 [`super::wgpu_conv`] 共同构成过渡期安全执行层。

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use zenui_gpu::{
    AcquireOutcome, BackendCapabilities, BindGroupDescriptor, BindGroupId, BindSlotLayoutId,
    BindSlotResource, BufferDescriptor, BufferId, BufferUsages, ColorSpace,
    ComputePipelineDescriptor, ComputePipelineId, DeviceEpoch, DeviceRequest, Extent3d,
    ExternalTextureDesc, ExternalTextureHandle, GpuAdapterInfo, GpuError, LiveResourceCounts,
    PowerPreference, PresentParams, ReadbackPixels, RenderBackend, RenderDevice,
    RenderPipelineDescriptor, RenderPipelineId, RenderSurface, SamplerDescriptor, SamplerId,
    StaticBindLayoutDescriptor, SurfaceAlphaMode, SurfaceConfig, TextureCopyOrigin,
    TextureDataLayout, TextureDescriptor, TextureDimension, TextureFormat, TextureId,
    TextureUsages, TextureViewDescriptor, TextureViewId, TransientPoolStats, TransientResourceRole,
    UploadRingSlice, ValidatedTexMeta, VertexStepMode, mip_extent,
    validate_texture_view_descriptor,
};

pub use super::wgpu_conv::adapter_info_from_wgpu;
use super::wgpu_conv::{
    capabilities_from_wgpu, extract_wgpu_wgsl_source, from_wgpu_format, gcd_u64, to_wgpu_address,
    to_wgpu_binding_type, to_wgpu_buffer_usages, to_wgpu_color_targets, to_wgpu_depth_stencil,
    to_wgpu_dimension, to_wgpu_filter, to_wgpu_format, to_wgpu_mipmap_filter, to_wgpu_stages,
    to_wgpu_texture_usages, to_wgpu_topology, to_wgpu_vertex_attributes, to_wgpu_view_dimension,
    wgpu_readback_buffer_slice,
};
use super::wgpu_recorder::{PassBuffer, WgpuCommandBuffer, WgpuCommandRecorder};

static NEXT_WGPU_DEVICE_EPOCH: AtomicU64 = AtomicU64::new(1);

/// 过渡期薄 `wgpu` 后端入口（实现 [`zenui_gpu::RenderBackend`]）。
#[derive(Clone, Copy, Debug, Default)]
pub struct WgpuBackend;

impl RenderBackend for WgpuBackend {
    type Device = WgpuDevice;

    fn name(&self) -> &'static str {
        "wgpu"
    }

    fn create_headless_device(&self, request: &DeviceRequest) -> Result<Self::Device, GpuError> {
        let power_preference = match request.power_preference {
            PowerPreference::LowPower => wgpu::PowerPreference::LowPower,
            PowerPreference::HighPerformance => wgpu::PowerPreference::HighPerformance,
        };
        let label = request.label.as_deref().unwrap_or("zenui render device");
        let block_min = request
            .suballocated_block_bytes
            .0
            .clamp(4 * 1024 * 1024, u64::MAX - 1);
        let block_max = request.suballocated_block_bytes.1.max(block_min + 1);

        pollster::block_on(async {
            let instance = wgpu::Instance::default();
            let attempts: &[bool] = if request.force_fallback_adapter {
                &[true]
            } else {
                &[false, true]
            };
            let mut last_device_err: Option<String> = None;
            for &force_fallback in attempts {
                let Ok(adapter) = instance
                    .request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference,
                        compatible_surface: None,
                        force_fallback_adapter: force_fallback,
                        ..Default::default()
                    })
                    .await
                else {
                    continue;
                };
                let adapter_limits = adapter.limits();
                let required_limits = wgpu::Limits {
                    max_non_sampler_bindings: adapter_limits
                        .max_non_sampler_bindings
                        .min(request.max_non_sampler_bindings),
                    ..Default::default()
                };
                let required_features = adapter.features() & wgpu::Features::DUAL_SOURCE_BLENDING;
                let desc = wgpu::DeviceDescriptor {
                    label: Some(label),
                    required_features,
                    required_limits,
                    memory_hints: wgpu::MemoryHints::Manual {
                        suballocated_device_memory_block_size: block_min..block_max,
                    },
                    ..Default::default()
                };
                match adapter.request_device(&desc).await {
                    Ok((device, queue)) => {
                        let info = adapter_info_from_wgpu(&adapter);
                        return Ok(WgpuDevice::from_raw_parts(device, queue, Some(info)));
                    }
                    Err(error) => {
                        last_device_err = Some(error.to_string());
                    }
                }
            }
            Err(match last_device_err {
                Some(message) => GpuError::NoDevice { message },
                None => GpuError::NoAdapter,
            })
        })
    }
}

pub(super) struct WgpuTextureViewEntry {
    pub(super) view: wgpu::TextureView,
    pub(super) mip_level_count: u32,
    pub(super) format: TextureFormat,
    pub(super) width: u32,
    pub(super) height: u32,
}

#[derive(Default)]
pub(super) struct ResourceTables {
    pub(super) buffers: HashMap<u64, wgpu::Buffer>,
    pub(super) textures: HashMap<u64, wgpu::Texture>,
    pub(super) texture_views: HashMap<u64, WgpuTextureViewEntry>,
    pub(super) samplers: HashMap<u64, wgpu::Sampler>,
    pub(super) bind_slot_layouts: HashMap<u64, wgpu::BindGroupLayout>,
    pub(super) bind_groups: HashMap<u64, wgpu::BindGroup>,
    pub(super) render_pipelines: HashMap<u64, (wgpu::RenderPipeline, u32)>,
    pub(super) compute_pipelines: HashMap<u64, (wgpu::ComputePipeline, u32)>,
    pub(super) external_textures: HashMap<
        u64,
        (
            ExternalTextureHandle,
            ExternalTextureDesc,
            Option<TextureViewId>,
        ),
    >,
    pub(super) transient_textures: HashMap<u64, (TransientResourceRole, u64)>,
    pub(super) aliasing_barriers_issued: u64,
}

#[derive(Default)]
struct UploadRingState {
    buffer: Option<BufferId>,
    /// 同一帧内扩容退下的旧环形缓冲，延迟到 `reset_upload_ring` 再销毁，避免帧内先录制的通道找不到旧句柄。
    retired: Vec<BufferId>,
    capacity: u64,
    cursor: u64,
}

struct WgpuDeviceInner {
    epoch: DeviceEpoch,
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_info: GpuAdapterInfo,
    capabilities: BackendCapabilities,
    next_id: AtomicU64,
    submit_count: AtomicU64,
    fence_signaled: AtomicU64,
    fence_completed: AtomicU64,
    tables: RwLock<ResourceTables>,
    upload_ring: Mutex<UploadRingState>,
}

/// 实现 [`zenui_gpu::RenderDevice`] 的薄 `wgpu` 设备句柄（内部由 `Arc` 共享，克隆廉价）。
#[derive(Clone)]
pub struct WgpuDevice {
    inner: Arc<WgpuDeviceInner>,
}

impl WgpuDevice {
    /// 从已有的 `wgpu::Device` 与 `wgpu::Queue` 构造 [`WgpuDevice`]（供宿主复用适配器创建渲染器）。
    #[must_use]
    pub fn from_raw_parts(
        device: wgpu::Device,
        queue: wgpu::Queue,
        adapter_info: Option<GpuAdapterInfo>,
    ) -> Self {
        let capabilities = capabilities_from_wgpu(&device);
        let info = adapter_info.unwrap_or_else(|| GpuAdapterInfo {
            name: String::from("external wgpu device"),
            backend: String::from("wgpu"),
            device_type: String::from("Unknown"),
            driver: String::new(),
            driver_info: String::new(),
            fallback: false,
        });
        let raw_epoch = NEXT_WGPU_DEVICE_EPOCH.fetch_add(1, Ordering::Relaxed);
        let epoch = DeviceEpoch::new(raw_epoch).expect("device epoch starts at 1");
        Self {
            inner: Arc::new(WgpuDeviceInner {
                epoch,
                device,
                queue,
                adapter_info: info,
                capabilities,
                next_id: AtomicU64::new(1),
                submit_count: AtomicU64::new(0),
                fence_signaled: AtomicU64::new(0),
                fence_completed: AtomicU64::new(0),
                tables: RwLock::new(ResourceTables::default()),
                upload_ring: Mutex::new(UploadRingState::default()),
            }),
        }
    }

    /// 返回经 [`RenderDevice::submit`] 提交至队列的累计次数（用于验证单提交渲染图门禁）。
    #[must_use]
    pub fn submit_count(&self) -> u64 {
        self.inner.submit_count.load(Ordering::Relaxed)
    }

    fn alloc_raw_id(&self) -> u64 {
        self.inner.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(super) fn with_tables_read<R>(&self, f: impl FnOnce(&ResourceTables) -> R) -> R {
        let tables = self.inner.tables.read().expect("wgpu tables lock");
        f(&tables)
    }

    fn with_tables_write<R>(&self, f: impl FnOnce(&mut ResourceTables) -> R) -> R {
        let mut tables = self.inner.tables.write().expect("wgpu tables lock");
        f(&mut tables)
    }

    pub(super) fn note_aliasing_barriers(&self, count: u64) {
        if count > 0 {
            let mut tables = self.inner.tables.write().expect("wgpu tables lock");
            tables.aliasing_barriers_issued = tables.aliasing_barriers_issued.saturating_add(count);
        }
    }

    /// 登记外部纹理并绑定当前设备内的 [`TextureViewId`]（供 `sdf_image` 与 [`zenui_gpu::SurfaceLease`] 直接采样）。
    pub fn register_external_texture_view(
        &self,
        desc: ExternalTextureDesc,
        view: TextureViewId,
    ) -> Result<ExternalTextureHandle, GpuError> {
        if desc.width == 0 || desc.height == 0 {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: String::from("external texture dimensions must be non-zero"),
            });
        }
        if let Some(crop) = desc.source_crop {
            let x_ok = crop
                .x
                .checked_add(crop.width)
                .is_some_and(|end| crop.width > 0 && end <= desc.width);
            let y_ok = crop
                .y
                .checked_add(crop.height)
                .is_some_and(|end| crop.height > 0 && end <= desc.height);
            if !(x_ok && y_ok) {
                return Err(GpuError::ExternalSurfaceInvalid {
                    message: String::from("external texture source_crop is empty or out of bounds"),
                });
            }
        }
        let raw = self.alloc_raw_id();
        let handle =
            ExternalTextureHandle::new(raw, 1, self.inner.epoch).expect("non-zero external id");
        self.with_tables_write(|t| {
            let Some(view_entry) = t.texture_views.get(&view.raw()) else {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("unknown texture view id {}", view.raw()),
                });
            };
            let tex = view_entry.view.texture();
            if tex.dimension() != wgpu::TextureDimension::D2 {
                return Err(GpuError::ExternalSurfaceInvalid {
                    message: String::from("external texture must be 2D"),
                });
            }
            if !tex.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
                return Err(GpuError::ExternalSurfaceInvalid {
                    message: String::from("external texture missing TEXTURE_BINDING usage"),
                });
            }
            if view_entry.width != desc.width
                || view_entry.height != desc.height
                || view_entry.format != desc.format
            {
                return Err(GpuError::ExternalSurfaceInvalid {
                    message: String::from(
                        "external texture descriptor dimensions or format do not match backing texture",
                    ),
                });
            }
            t.external_textures.insert(raw, (handle, desc, Some(view)));
            Ok(handle)
        })
    }

    /// 校验外部纹理句柄仍属于当前设备纪元且底层视图存活，返回 `(TextureViewId, ExternalTextureDesc)`。
    pub fn external_texture_view(
        &self,
        handle: ExternalTextureHandle,
    ) -> Result<(TextureViewId, ExternalTextureDesc), GpuError> {
        if handle.epoch() != self.inner.epoch {
            return Err(GpuError::ExternalSurfaceInvalid {
                message: format!("external texture epoch mismatch ({})", handle.epoch().get()),
            });
        }
        self.with_tables_read(|t| {
            let (_, desc, view) = t
                .external_textures
                .get(&handle.id())
                .filter(|(stored, _, _)| *stored == handle)?;
            let v = (*view).filter(|v| t.texture_views.contains_key(&v.raw()))?;
            Some((v, *desc))
        })
        .ok_or_else(|| GpuError::ExternalSurfaceInvalid {
            message: format!(
                "external texture {} is unregistered or unbound",
                handle.id()
            ),
        })
    }

    /// 过渡期内部访问：底层 `wgpu::Device`。
    #[must_use]
    pub(crate) fn wgpu_device(&self) -> &wgpu::Device {
        &self.inner.device
    }

    /// 过渡期内部访问：底层 `wgpu::Queue`。
    #[must_use]
    pub(crate) fn wgpu_queue(&self) -> &wgpu::Queue {
        &self.inner.queue
    }

    /// 过渡期内部访问：取出句柄对应的 `wgpu::Texture` 克隆。
    #[must_use]
    pub(crate) fn raw_texture(&self, id: TextureId) -> Option<wgpu::Texture> {
        self.with_tables_read(|t| t.textures.get(&id.raw()).cloned())
    }

    fn adopt_surface_texture(
        &self,
        texture: wgpu::Texture,
        view: wgpu::TextureView,
    ) -> (TextureId, TextureViewId) {
        let tex_raw = self.alloc_raw_id();
        let view_raw = self.alloc_raw_id();
        let format = from_wgpu_format(texture.format()).unwrap_or(TextureFormat::Bgra8Unorm);
        let width = texture.width();
        let height = texture.height();
        let mut tables = self.inner.tables.write().expect("wgpu tables lock");
        tables.textures.insert(tex_raw, texture);
        tables.texture_views.insert(
            view_raw,
            WgpuTextureViewEntry {
                view,
                mip_level_count: 1,
                format,
                width,
                height,
            },
        );
        (
            TextureId::from_raw(tex_raw).expect("non-zero id"),
            TextureViewId::from_raw(view_raw).expect("non-zero id"),
        )
    }

    /// 在线程局部 `Internal` / `OutOfMemory` / `Validation` 错误作用域内执行 `wgpu` 调用，
    /// 直接复用 `wgpu-core` 唯一真源校验并按 LIFO 顺序无阻塞回收首个错误（绝不触发默认错误处理器 panic）。
    pub(super) fn with_error_scope_output<R>(
        &self,
        f: impl FnOnce() -> R,
    ) -> (R, Option<GpuError>) {
        let internal = self
            .inner
            .device
            .push_error_scope(wgpu::ErrorFilter::Internal);
        let oom = self
            .inner
            .device
            .push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = self
            .inner
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let out = f();
        let val_err = pollster::block_on(validation.pop());
        let oom_err = pollster::block_on(oom.pop());
        let int_err = pollster::block_on(internal.pop());
        let err = if let Some(e) = val_err {
            Some(GpuError::InvalidDescriptor {
                message: e.to_string(),
            })
        } else if let Some(e) = oom_err {
            Some(GpuError::OutOfMemory {
                message: e.to_string(),
            })
        } else {
            int_err.map(|e| GpuError::Validation {
                message: e.to_string(),
            })
        };
        (out, err)
    }

    pub(super) fn with_error_scope<R>(&self, f: impl FnOnce() -> R) -> Result<R, GpuError> {
        let (out, err) = self.with_error_scope_output(f);
        match err {
            Some(e) => Err(e),
            None => Ok(out),
        }
    }

    /// 过渡期桥接：在错误作用域内结束调用方持有的 `wgpu::CommandEncoder`，捕获 `wgpu-core` 延迟的通道/拷贝校验错误。
    pub fn finish_raw_encoder(
        &self,
        encoder: wgpu::CommandEncoder,
    ) -> Result<wgpu::CommandBuffer, GpuError> {
        self.with_error_scope(|| encoder.finish())
    }

    /// 过渡期桥接：在错误作用域内结束并提交调用方持有的 `wgpu::CommandEncoder`，不触发 `wgpu` 默认错误处理器 panic。
    pub fn finish_and_submit_encoder(&self, encoder: wgpu::CommandEncoder) -> Result<(), GpuError> {
        let cb = self.finish_raw_encoder(encoder)?;
        self.with_error_scope(|| {
            self.inner.queue.submit(std::iter::once(cb));
        })
    }

    fn raw_buffer(&self, id: BufferId) -> Option<wgpu::Buffer> {
        self.with_tables_read(|t| t.buffers.get(&id.raw()).cloned())
    }

    fn resolve_bind_group_layouts(
        &self,
        ids: &[BindSlotLayoutId],
    ) -> Result<Vec<wgpu::BindGroupLayout>, GpuError> {
        let max_bg = self.inner.device.limits().max_bind_groups as usize;
        if ids.len() > max_bg {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "bind_slot_layouts count {} exceeds max_bind_groups {max_bg}",
                    ids.len()
                ),
            });
        }
        self.with_tables_read(|tables| {
            ids.iter()
                .map(|id| {
                    tables
                        .bind_slot_layouts
                        .get(&id.raw())
                        .cloned()
                        .ok_or_else(|| GpuError::InvalidDescriptor {
                            message: format!("unknown bind slot layout id {}", id.raw()),
                        })
                })
                .collect()
        })
    }
}

impl RenderDevice for WgpuDevice {
    type CommandBuffer = WgpuCommandBuffer;
    type Recorder = WgpuCommandRecorder;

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
        let buffer = self.with_error_scope(|| {
            self.inner.device.create_buffer(&wgpu::BufferDescriptor {
                label: desc.label,
                size: desc.size,
                usage: to_wgpu_buffer_usages(desc.usage),
                mapped_at_creation: false,
            })
        })?;
        let raw = self.alloc_raw_id();
        self.with_tables_write(|t| t.buffers.insert(raw, buffer));
        Ok(BufferId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_buffer(&self, id: BufferId) {
        self.with_tables_write(|t| t.buffers.remove(&id.raw()));
    }

    fn write_buffer(&self, buffer: BufferId, offset: u64, data: &[u8]) -> Result<(), GpuError> {
        let buf = self
            .raw_buffer(buffer)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown buffer id {}", buffer.raw()),
            })?;
        self.with_error_scope(|| {
            self.inner.queue.write_buffer(&buf, offset, data);
        })
    }

    fn stage_upload_slice(&self, alignment: u64, data: &[u8]) -> Result<UploadRingSlice, GpuError> {
        if alignment == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("upload slice alignment must be non-zero"),
            });
        }
        let copy_align = wgpu::COPY_BUFFER_ALIGNMENT;
        // 取 `lcm(alignment, 4)`，同时满足调用方对齐约束与 WebGPU `COPY_BUFFER_ALIGNMENT = 4`。
        let gcd = gcd_u64(alignment, copy_align);
        let step_align =
            alignment
                .checked_mul(copy_align / gcd)
                .ok_or_else(|| GpuError::OutOfMemory {
                    message: String::from("upload ring alignment overflow"),
                })?;
        let size = data.len() as u64;
        let advance = size
            .checked_next_multiple_of(copy_align)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("upload slice size alignment overflow"),
            })?
            .max(copy_align);
        let mut ring = self.inner.upload_ring.lock().expect("upload ring lock");
        let offset = ring
            .cursor
            .checked_next_multiple_of(step_align)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("upload ring cursor alignment overflow"),
            })?;
        let end = offset
            .checked_add(advance)
            .ok_or_else(|| GpuError::OutOfMemory {
                message: String::from("upload ring offset overflow"),
            })?;
        let (buf_id, write_offset) = if end > ring.capacity || ring.buffer.is_none() {
            let new_cap = end
                .max(64 * 1024)
                .checked_next_power_of_two()
                .ok_or_else(|| GpuError::OutOfMemory {
                    message: String::from("upload ring capacity overflow"),
                })?;
            // 先创建新缓冲成功再替换并退旧，避免创建失败时旧句柄泄露。
            let new_buf = self.create_buffer(&BufferDescriptor {
                label: Some("zenui gpu upload ring"),
                size: new_cap,
                usage: BufferUsages::UNIFORM
                    | BufferUsages::VERTEX
                    | BufferUsages::INDEX
                    | BufferUsages::STORAGE
                    | BufferUsages::COPY_SRC
                    | BufferUsages::COPY_DST,
            })?;
            if let Some(old_id) = ring.buffer.replace(new_buf) {
                ring.retired.push(old_id);
            }
            ring.capacity = new_cap;
            ring.cursor = advance;
            (new_buf, 0)
        } else {
            let buf_id = ring.buffer.expect("ring buffer present");
            ring.cursor = end;
            (buf_id, offset)
        };
        // 保持 `upload_ring -> tables` 锁序写入，杜绝与并发 `reset_upload_ring` 的 TOCTOU 竞态；
        // 对非 4 字节倍数的 `data` 分段写入并零填充末 4 字节块（`advance` 已预留齐整容量）。
        if !data.is_empty() {
            let prefix_len = data.len() & !(copy_align as usize - 1);
            if prefix_len > 0 {
                self.write_buffer(buf_id, write_offset, &data[..prefix_len])?;
            }
            if prefix_len < data.len() {
                let mut tail = [0u8; 4];
                let rem = data.len() - prefix_len;
                tail[..rem].copy_from_slice(&data[prefix_len..]);
                self.write_buffer(buf_id, write_offset + prefix_len as u64, &tail)?;
            }
        }
        Ok(UploadRingSlice {
            buffer: buf_id,
            offset: write_offset,
            size,
        })
    }

    fn reset_upload_ring(&self) {
        let retired = {
            let mut ring = self.inner.upload_ring.lock().expect("upload ring lock");
            ring.cursor = 0;
            std::mem::take(&mut ring.retired)
        };
        for id in retired {
            self.destroy_buffer(id);
        }
    }

    fn create_texture(&self, desc: &TextureDescriptor<'_>) -> Result<TextureId, GpuError> {
        let texture = self.with_error_scope(|| {
            self.inner.device.create_texture(&wgpu::TextureDescriptor {
                label: desc.label,
                size: wgpu::Extent3d {
                    width: desc.size.width,
                    height: desc.size.height,
                    depth_or_array_layers: desc.size.depth_or_array_layers,
                },
                mip_level_count: desc.mip_level_count,
                sample_count: desc.sample_count,
                dimension: to_wgpu_dimension(desc.dimension),
                format: to_wgpu_format(desc.format),
                usage: to_wgpu_texture_usages(desc.usage),
                view_formats: &[],
            })
        })?;
        let raw = self.alloc_raw_id();
        self.with_tables_write(|t| t.textures.insert(raw, texture));
        Ok(TextureId::from_raw(raw).expect("non-zero id"))
    }

    fn create_texture_view(
        &self,
        texture: TextureId,
        desc: &TextureViewDescriptor<'_>,
    ) -> Result<TextureViewId, GpuError> {
        let tex = self
            .raw_texture(texture)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown texture id {}", texture.raw()),
            })?;
        let tex_fmt =
            from_wgpu_format(tex.format()).ok_or_else(|| GpuError::UnsupportedFormat {
                format: TextureFormat::Rgba8Unorm,
            })?;
        let tex_dim = match tex.dimension() {
            wgpu::TextureDimension::D3 => TextureDimension::D3,
            _ => TextureDimension::D2,
        };
        let tex_meta = ValidatedTexMeta {
            size: Extent3d {
                width: tex.width(),
                height: tex.height(),
                depth_or_array_layers: tex.depth_or_array_layers(),
            },
            format: tex_fmt,
            dimension: tex_dim,
            usage: TextureUsages::TEXTURE_BINDING,
            mip_levels: tex.mip_level_count(),
        };
        let (view_fmt, _view_dim, base_mip_level, mip_level_count) =
            validate_texture_view_descriptor(&tex_meta, desc)?;
        let ext = mip_extent(&tex_meta, base_mip_level);
        let view = self.with_error_scope(|| {
            tex.create_view(&wgpu::TextureViewDescriptor {
                label: desc.label,
                format: desc.format.map(to_wgpu_format),
                dimension: desc.dimension.map(to_wgpu_view_dimension),
                base_mip_level,
                mip_level_count: Some(mip_level_count),
                ..Default::default()
            })
        })?;
        let raw = self.alloc_raw_id();
        self.with_tables_write(|t| {
            t.texture_views.insert(
                raw,
                WgpuTextureViewEntry {
                    view,
                    mip_level_count,
                    format: view_fmt,
                    width: ext.width,
                    height: ext.height,
                },
            )
        });
        Ok(TextureViewId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_texture(&self, id: TextureId) {
        self.with_tables_write(|t| {
            t.textures.remove(&id.raw());
            t.transient_textures.remove(&id.raw());
        });
    }

    fn destroy_texture_view(&self, id: TextureViewId) {
        self.with_tables_write(|t| t.texture_views.remove(&id.raw()));
    }

    fn texture_view_info(&self, view: TextureViewId) -> Option<(TextureFormat, u32, u32)> {
        self.with_tables_read(|t| {
            let entry = t.texture_views.get(&view.raw())?;
            Some((entry.format, entry.width, entry.height))
        })
    }

    fn texture_view_mip_levels(&self, view: TextureViewId) -> Option<u32> {
        self.with_tables_read(|t| Some(t.texture_views.get(&view.raw())?.mip_level_count))
    }

    fn write_texture_region(
        &self,
        dst: TextureCopyOrigin,
        data: &[u8],
        layout: TextureDataLayout,
        extent: Extent3d,
    ) -> Result<(), GpuError> {
        let tex = self
            .raw_texture(dst.texture)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown texture id {}", dst.texture.raw()),
            })?;
        self.with_error_scope(|| {
            self.inner.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: dst.mip_level,
                    origin: wgpu::Origin3d {
                        x: dst.origin.x,
                        y: dst.origin.y,
                        z: dst.origin.z,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: layout.offset,
                    bytes_per_row: Some(layout.bytes_per_row),
                    rows_per_image: layout.rows_per_image,
                },
                wgpu::Extent3d {
                    width: extent.width,
                    height: extent.height,
                    depth_or_array_layers: extent.depth_or_array_layers,
                },
            );
        })
    }

    fn create_sampler(&self, desc: &SamplerDescriptor<'_>) -> Result<SamplerId, GpuError> {
        let sampler = self.with_error_scope(|| {
            self.inner.device.create_sampler(&wgpu::SamplerDescriptor {
                label: desc.label,
                address_mode_u: to_wgpu_address(desc.address_mode_u),
                address_mode_v: to_wgpu_address(desc.address_mode_v),
                address_mode_w: to_wgpu_address(desc.address_mode_w),
                mag_filter: to_wgpu_filter(desc.mag_filter),
                min_filter: to_wgpu_filter(desc.min_filter),
                mipmap_filter: to_wgpu_mipmap_filter(desc.mipmap_filter),
                ..Default::default()
            })
        })?;
        let raw = self.alloc_raw_id();
        self.with_tables_write(|t| t.samplers.insert(raw, sampler));
        Ok(SamplerId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_sampler(&self, id: SamplerId) {
        self.with_tables_write(|t| t.samplers.remove(&id.raw()));
    }

    fn create_bind_slot_layout(
        &self,
        desc: &StaticBindLayoutDescriptor<'_>,
    ) -> Result<BindSlotLayoutId, GpuError> {
        let entries: Vec<wgpu::BindGroupLayoutEntry> = desc
            .entries
            .iter()
            .map(|entry| wgpu::BindGroupLayoutEntry {
                binding: entry.binding,
                visibility: to_wgpu_stages(entry.visibility),
                ty: to_wgpu_binding_type(entry.kind),
                count: None,
            })
            .collect();
        let layout = self.with_error_scope(|| {
            self.inner
                .device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: desc.label,
                    entries: &entries,
                })
        })?;
        let raw = self.alloc_raw_id();
        self.with_tables_write(|t| t.bind_slot_layouts.insert(raw, layout));
        Ok(BindSlotLayoutId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_bind_slot_layout(&self, id: BindSlotLayoutId) {
        self.with_tables_write(|t| t.bind_slot_layouts.remove(&id.raw()));
    }

    fn create_bind_group(&self, desc: &BindGroupDescriptor<'_>) -> Result<BindGroupId, GpuError> {
        enum ResolvedBindResource {
            Buffer {
                buffer: wgpu::Buffer,
                offset: u64,
                size: Option<NonZeroU64>,
            },
            TextureView(wgpu::TextureView),
            Sampler(wgpu::Sampler),
        }

        // 先克隆句柄再释放 `tables` 读锁，确保锁序严格满足 `tables -> wgpu`。
        let (layout, resolved_entries) = self.with_tables_read(|tables| {
            let layout = tables
                .bind_slot_layouts
                .get(&desc.layout.raw())
                .cloned()
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("unknown bind slot layout id {}", desc.layout.raw()),
                })?;
            let mut resolved = Vec::with_capacity(desc.entries.len());
            for entry in desc.entries {
                let res = match entry.resource {
                    BindSlotResource::Buffer {
                        buffer,
                        offset,
                        size,
                    } => {
                        let buf = tables.buffers.get(&buffer.raw()).cloned().ok_or_else(|| {
                            GpuError::InvalidDescriptor {
                                message: format!("unknown buffer id {}", buffer.raw()),
                            }
                        })?;
                        let non_zero_size = match size {
                            Some(0) => {
                                return Err(GpuError::InvalidDescriptor {
                                    message: String::from(
                                        "bind group buffer slice size must be non-zero",
                                    ),
                                });
                            }
                            Some(n) => NonZeroU64::new(n),
                            None => None,
                        };
                        ResolvedBindResource::Buffer {
                            buffer: buf,
                            offset,
                            size: non_zero_size,
                        }
                    }
                    BindSlotResource::TextureView(view_id) => {
                        let view = tables
                            .texture_views
                            .get(&view_id.raw())
                            .map(|entry| entry.view.clone())
                            .ok_or_else(|| GpuError::InvalidDescriptor {
                                message: format!("unknown texture view id {}", view_id.raw()),
                            })?;
                        ResolvedBindResource::TextureView(view)
                    }
                    BindSlotResource::Sampler(sampler_id) => {
                        let sampler =
                            tables
                                .samplers
                                .get(&sampler_id.raw())
                                .cloned()
                                .ok_or_else(|| GpuError::InvalidDescriptor {
                                    message: format!("unknown sampler id {}", sampler_id.raw()),
                                })?;
                        ResolvedBindResource::Sampler(sampler)
                    }
                };
                resolved.push((entry.binding, res));
            }
            Ok((layout, resolved))
        })?;
        let entries: Vec<wgpu::BindGroupEntry<'_>> = resolved_entries
            .iter()
            .map(|(binding, res)| wgpu::BindGroupEntry {
                binding: *binding,
                resource: match res {
                    ResolvedBindResource::Buffer {
                        buffer,
                        offset,
                        size,
                    } => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer,
                        offset: *offset,
                        size: *size,
                    }),
                    ResolvedBindResource::TextureView(view) => {
                        wgpu::BindingResource::TextureView(view)
                    }
                    ResolvedBindResource::Sampler(sampler) => {
                        wgpu::BindingResource::Sampler(sampler)
                    }
                },
            })
            .collect();
        let bind_group = self.with_error_scope(|| {
            self.inner
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: desc.label,
                    layout: &layout,
                    entries: &entries,
                })
        })?;
        let raw = self.alloc_raw_id();
        self.with_tables_write(|t| t.bind_groups.insert(raw, bind_group));
        Ok(BindGroupId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_bind_group(&self, id: BindGroupId) {
        self.with_tables_write(|t| t.bind_groups.remove(&id.raw()));
    }

    fn create_render_pipeline(
        &self,
        desc: &RenderPipelineDescriptor<'_>,
    ) -> Result<RenderPipelineId, GpuError> {
        let wgsl = extract_wgpu_wgsl_source(desc.shader.source)?;
        let max_vb = self.inner.device.limits().max_vertex_buffers as usize;
        if desc.vertex_buffers.len() > max_vb {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "vertex_buffers count {} exceeds max_vertex_buffers {max_vb}",
                    desc.vertex_buffers.len()
                ),
            });
        }
        let owned_bgls = self.resolve_bind_group_layouts(desc.bind_slot_layouts)?;
        let bgls: Vec<Option<&wgpu::BindGroupLayout>> = owned_bgls.iter().map(Some).collect();
        let attr_vecs = to_wgpu_vertex_attributes(desc.vertex_buffers)?;
        let vb_layouts: Vec<Option<wgpu::VertexBufferLayout<'_>>> = desc
            .vertex_buffers
            .iter()
            .zip(attr_vecs.iter())
            .map(|(vb, attrs)| {
                Some(wgpu::VertexBufferLayout {
                    array_stride: vb.array_stride,
                    step_mode: match vb.step_mode {
                        VertexStepMode::Vertex => wgpu::VertexStepMode::Vertex,
                        VertexStepMode::Instance => wgpu::VertexStepMode::Instance,
                    },
                    attributes: attrs,
                })
            })
            .collect();
        let targets = to_wgpu_color_targets(desc.color_targets);
        let depth_stencil = desc.depth_stencil.map(to_wgpu_depth_stencil);
        let pipeline = self.with_error_scope(|| {
            let module = self
                .inner
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: desc.shader.label.or(desc.label),
                    source: wgpu::ShaderSource::Wgsl(wgsl.into()),
                });
            let pipeline_layout =
                self.inner
                    .device
                    .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: desc.label,
                        bind_group_layouts: &bgls,
                        immediate_size: desc.root_constants_bytes,
                    });
            let fragment = desc.shader.fragment_entry.map(|entry| wgpu::FragmentState {
                module: &module,
                entry_point: Some(entry),
                targets: &targets,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            });
            self.inner
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: desc.label,
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: desc.shader.vertex_entry,
                        buffers: &vb_layouts,
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                    },
                    fragment,
                    primitive: wgpu::PrimitiveState {
                        topology: to_wgpu_topology(desc.topology),
                        ..Default::default()
                    },
                    depth_stencil,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
        })?;
        let raw = self.alloc_raw_id();
        self.with_tables_write(|t| {
            t.render_pipelines
                .insert(raw, (pipeline, desc.root_constants_bytes))
        });
        Ok(RenderPipelineId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_render_pipeline(&self, id: RenderPipelineId) {
        self.with_tables_write(|t| t.render_pipelines.remove(&id.raw()));
    }

    fn create_compute_pipeline(
        &self,
        desc: &ComputePipelineDescriptor<'_>,
    ) -> Result<ComputePipelineId, GpuError> {
        let wgsl = extract_wgpu_wgsl_source(desc.shader.source)?;
        let owned_bgls = self.resolve_bind_group_layouts(desc.bind_slot_layouts)?;
        let bgls: Vec<Option<&wgpu::BindGroupLayout>> = owned_bgls.iter().map(Some).collect();
        let pipeline = self.with_error_scope(|| {
            let module = self
                .inner
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: desc.shader.label.or(desc.label),
                    source: wgpu::ShaderSource::Wgsl(wgsl.into()),
                });
            let pipeline_layout =
                self.inner
                    .device
                    .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: desc.label,
                        bind_group_layouts: &bgls,
                        immediate_size: desc.root_constants_bytes,
                    });
            self.inner
                .device
                .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: desc.label,
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: desc.shader.compute_entry,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    cache: None,
                })
        })?;
        let raw = self.alloc_raw_id();
        self.with_tables_write(|t| {
            t.compute_pipelines
                .insert(raw, (pipeline, desc.root_constants_bytes))
        });
        Ok(ComputePipelineId::from_raw(raw).expect("non-zero id"))
    }

    fn destroy_compute_pipeline(&self, id: ComputePipelineId) {
        self.with_tables_write(|t| t.compute_pipelines.remove(&id.raw()));
    }

    fn acquire_transient_texture(
        &self,
        role: TransientResourceRole,
        desc: &TextureDescriptor<'_>,
    ) -> Result<(TextureId, TextureViewId), GpuError> {
        let tex_id = self.create_texture(desc)?;
        let view_id = match self.create_texture_view(tex_id, &TextureViewDescriptor::default()) {
            Ok(v) => v,
            Err(error) => {
                self.destroy_texture(tex_id);
                return Err(error);
            }
        };
        let bytes = u64::from(desc.size.width)
            .saturating_mul(u64::from(desc.size.height))
            .saturating_mul(u64::from(desc.size.depth_or_array_layers))
            .saturating_mul(u64::from(desc.format.bytes_per_pixel()));
        self.with_tables_write(|t| t.transient_textures.insert(tex_id.raw(), (role, bytes)));
        Ok((tex_id, view_id))
    }

    fn release_transient_texture(&self, texture: TextureId, view: TextureViewId) {
        self.destroy_texture_view(view);
        self.destroy_texture(texture);
    }

    fn transient_pool_stats(&self) -> TransientPoolStats {
        self.with_tables_read(|tables| {
            let count = tables.transient_textures.len();
            let bytes = tables
                .transient_textures
                .values()
                .map(|&(_, b)| b)
                .fold(0u64, u64::saturating_add);
            TransientPoolStats {
                active_textures: count,
                // 过渡期 `wgpu` 适配器按需创建并在 `release_transient_texture` 时立即销毁，不驻留空闲池。
                pooled_textures: 0,
                estimated_bytes: bytes,
                aliasing_barriers_issued: tables.aliasing_barriers_issued,
            }
        })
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
        let handle =
            ExternalTextureHandle::new(raw, 1, self.inner.epoch).expect("non-zero external id");
        self.with_tables_write(|t| t.external_textures.insert(raw, (handle, desc, None)));
        Ok(handle)
    }

    fn unregister_external_texture(&self, handle: ExternalTextureHandle) {
        let mut tables = self.inner.tables.write().expect("wgpu tables lock");
        if tables
            .external_textures
            .get(&handle.id())
            .is_some_and(|(stored, _, _)| *stored == handle)
        {
            tables.external_textures.remove(&handle.id());
        }
    }

    fn is_external_texture_valid(&self, handle: ExternalTextureHandle) -> bool {
        if handle.epoch() != self.inner.epoch {
            return false;
        }
        self.with_tables_read(|tables| {
            tables
                .external_textures
                .get(&handle.id())
                .is_some_and(|(stored, _, view)| {
                    *stored == handle
                        && view.is_none_or(|v| tables.texture_views.contains_key(&v.raw()))
                })
        })
    }

    fn create_command_recorder(&self, label: Option<&str>) -> Self::Recorder {
        let (encoder, err) = self.with_error_scope_output(|| {
            self.inner
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label })
        });
        WgpuCommandRecorder {
            device: self.clone(),
            encoder,
            pass_buf: PassBuffer::with_error(err),
        }
    }

    fn finish_recorder(&self, recorder: Self::Recorder) -> Self::CommandBuffer {
        recorder.finish()
    }

    fn submit(&self, command_buffer: Self::CommandBuffer) -> Result<(), GpuError> {
        let cb = command_buffer.0?;
        self.inner.submit_count.fetch_add(1, Ordering::Relaxed);
        let res = self.with_error_scope(|| {
            self.inner.queue.submit(std::iter::once(cb));
        });
        if res.is_ok() {
            self.inner.fence_signaled.fetch_add(1, Ordering::Release);
        }
        res
    }

    fn readback_texture(
        &self,
        texture: TextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, GpuError> {
        if extent.width == 0 || extent.height == 0 || extent.depth_or_array_layers == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("readback extent must be non-zero"),
            });
        }
        let tex = self
            .raw_texture(texture)
            .ok_or_else(|| GpuError::ReadbackFailed {
                message: format!("unknown texture id {}", texture.raw()),
            })?;
        let expected_fmt = to_wgpu_format(format);
        if tex.format() != expected_fmt {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "readback format {expected_fmt:?} does not match texture format {:?}",
                    tex.format()
                ),
            });
        }
        if extent.width > tex.width()
            || extent.height > tex.height()
            || extent.depth_or_array_layers > tex.depth_or_array_layers()
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "readback extent ({}, {}, {}) exceeds texture size ({}, {}, {})",
                    extent.width,
                    extent.height,
                    extent.depth_or_array_layers,
                    tex.width(),
                    tex.height(),
                    tex.depth_or_array_layers()
                ),
            });
        }
        let bpp = format.bytes_per_pixel();
        let unpadded = extent
            .width
            .checked_mul(bpp)
            .ok_or_else(|| GpuError::ReadbackFailed {
                message: String::from("readback row stride overflow"),
            })?;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let bytes_per_row = unpadded.div_ceil(align).checked_mul(align).ok_or_else(|| {
            GpuError::ReadbackFailed {
                message: String::from("readback aligned row stride overflow"),
            }
        })?;
        let total_bytes = u64::from(bytes_per_row)
            .checked_mul(u64::from(extent.height))
            .and_then(|v| v.checked_mul(u64::from(extent.depth_or_array_layers)))
            .ok_or_else(|| GpuError::ReadbackFailed {
                message: String::from("readback buffer size overflow"),
            })?;
        let staging = self.with_error_scope(|| {
            self.inner.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("zenui gpu readback staging"),
                size: total_bytes,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        })?;
        let cmd = self.with_error_scope(|| {
            let mut encoder =
                self.inner
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("zenui gpu readback encoder"),
                    });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(extent.height),
                    },
                },
                wgpu::Extent3d {
                    width: extent.width,
                    height: extent.height,
                    depth_or_array_layers: extent.depth_or_array_layers,
                },
            );
            encoder.finish()
        })?;
        self.with_error_scope(|| {
            self.inner.queue.submit(std::iter::once(cmd));
        })?;

        let (tx, rx) = std::sync::mpsc::channel();
        self.with_error_scope(|| {
            staging
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |res| {
                    let _ = tx.send(res);
                });
        })?;
        self.inner
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| GpuError::ReadbackFailed {
                message: error.to_string(),
            })?;
        rx.recv()
            .map_err(|error| GpuError::ReadbackFailed {
                message: error.to_string(),
            })?
            .map_err(|error| GpuError::ReadbackFailed {
                message: error.to_string(),
            })?;
        let bytes = staging
            .slice(..)
            .get_mapped_range()
            .map_err(|error| GpuError::ReadbackFailed {
                message: error.to_string(),
            })?
            .to_vec();
        let _ = self.with_error_scope(|| staging.unmap());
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
        let src = self
            .raw_buffer(buffer)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown buffer id {}", buffer.raw()),
            })?;
        self.with_error_scope(|| {
            wgpu_readback_buffer_slice(&self.inner.device, &self.inner.queue, &src, offset, size)
        })?
    }

    fn signal_and_wait_fence(&self, timeout_ms: u32) -> Result<bool, GpuError> {
        let target = self.inner.fence_signaled.fetch_add(1, Ordering::AcqRel) + 1;
        self.wait_fence(target, timeout_ms)
    }

    fn wait_fence(&self, target: u64, timeout_ms: u32) -> Result<bool, GpuError> {
        if target == 0 || self.inner.fence_completed.load(Ordering::Acquire) >= target {
            return Ok(true);
        }
        let signaled = self.inner.fence_signaled.load(Ordering::Acquire);
        if signaled < target {
            // 尚未在本设备提交或发信到达 `target`，绝不误报就绪。
            return Ok(false);
        }
        let poll = wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_millis(u64::from(timeout_ms))),
        };
        match self.inner.device.poll(poll) {
            Ok(wgpu::PollStatus::QueueEmpty | wgpu::PollStatus::WaitSucceeded) => {
                self.inner
                    .fence_completed
                    .fetch_max(signaled, Ordering::Release);
                Ok(self.inner.fence_completed.load(Ordering::Acquire) >= target)
            }
            Ok(wgpu::PollStatus::Poll) => Ok(false),
            Err(wgpu::PollError::Timeout) => Ok(false),
            Err(error) => Err(GpuError::FenceFailed {
                message: error.to_string(),
            }),
        }
    }

    fn live_resource_counts(&self) -> LiveResourceCounts {
        // 内部持久上传环缓冲由设备统一管理并随 `reset_upload_ring` / `Drop` 回收，不计入调用方显式持有的缓冲计数。
        // 保持 `upload_ring < tables` 全局锁序，同时使 `buffers - ring_count` 快照在并发上传/重置下原子一致。
        let ring = self.inner.upload_ring.lock().expect("upload ring lock");
        let ring_count = usize::from(ring.buffer.is_some()) + ring.retired.len();
        self.with_tables_read(|tables| LiveResourceCounts {
            buffers: tables.buffers.len().saturating_sub(ring_count),
            textures: tables.textures.len(),
            texture_views: tables.texture_views.len(),
            samplers: tables.samplers.len(),
            bind_slot_layouts: tables.bind_slot_layouts.len(),
            bind_groups: tables.bind_groups.len(),
            render_pipelines: tables.render_pipelines.len(),
            compute_pipelines: tables.compute_pipelines.len(),
            external_textures: tables.external_textures.len(),
        })
    }
}

/// 过渡期 `wgpu::Surface` 适配器（实现 [`zenui_gpu::RenderSurface`]）。
pub struct WgpuSurface<'window> {
    surface: wgpu::Surface<'window>,
    device: WgpuDevice,
    config: SurfaceConfig,
    configured: bool,
}

/// [`WgpuSurface`] 获取的单帧后备缓冲，呈递或丢弃时自动注销临时纹理/视图句柄。
pub struct WgpuSurfaceFrame {
    device: WgpuDevice,
    frame: Option<wgpu::SurfaceTexture>,
    tex_id: TextureId,
    view_id: TextureViewId,
}

impl Drop for WgpuSurfaceFrame {
    fn drop(&mut self) {
        self.device.destroy_texture_view(self.view_id);
        self.device.destroy_texture(self.tex_id);
        // 未呈递帧在析构时由 `wgpu::SurfaceTexture::drop` 触发 discard/release；
        // 在错误作用域内释放，避免表面失效或展开期间触发未捕获校验错误 panic / 双重 panic。
        if let Some(surface_tex) = self.frame.take() {
            let _ = self.device.with_error_scope(|| drop(surface_tex));
        }
    }
}

impl<'window> WgpuSurface<'window> {
    /// 包装已有 `wgpu::Surface`、关联 [`WgpuDevice`] 与初始表面配置。
    ///
    /// 前置条件：若 `surface` 在包装前已经配置，则该配置必须成功且归属于同一 `device`。
    #[must_use]
    pub fn new(surface: wgpu::Surface<'window>, device: WgpuDevice, config: SurfaceConfig) -> Self {
        let configured = surface.get_configuration().is_some();
        Self {
            surface,
            device,
            config,
            configured,
        }
    }
}

impl RenderSurface<WgpuDevice> for WgpuSurface<'_> {
    type Frame = WgpuSurfaceFrame;

    fn config(&self) -> &SurfaceConfig {
        &self.config
    }

    fn configure(&mut self, device: &WgpuDevice, config: SurfaceConfig) -> Result<(), GpuError> {
        if config.width == 0 || config.height == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("surface dimensions must be non-zero"),
            });
        }
        if !self.supports_color_space(config.color_space) {
            return Err(GpuError::UnsupportedFeature {
                feature: format!(
                    "wgpu transitional surface does not support color space {:?}",
                    config.color_space
                ),
            });
        }
        let alpha_mode = match config.alpha_mode {
            SurfaceAlphaMode::Opaque => wgpu::CompositeAlphaMode::Opaque,
            SurfaceAlphaMode::PreMultiplied => wgpu::CompositeAlphaMode::PreMultiplied,
        };
        if let Err(err) = device.with_error_scope(|| {
            self.surface.configure(
                device.wgpu_device(),
                &wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
                    format: to_wgpu_format(config.format),
                    width: config.width,
                    height: config.height,
                    present_mode: wgpu::PresentMode::Fifo,
                    desired_maximum_frame_latency: config.buffer_count.saturating_sub(1).max(1),
                    alpha_mode,
                    view_formats: vec![],
                    color_space: Default::default(),
                },
            );
        }) {
            // 失败时 `wgpu::Surface::configure` 仍会覆盖其内部配置或卸下 presentation，必须标记未配置。
            self.configured = false;
            return Err(err);
        }
        self.device = device.clone();
        self.config = config;
        self.configured = true;
        Ok(())
    }

    fn acquire_next_frame(&mut self) -> AcquireOutcome<Self::Frame> {
        if !self.configured {
            return AcquireOutcome::Validation;
        }
        let Ok(acquired) = self
            .device
            .with_error_scope(|| self.surface.get_current_texture())
        else {
            return AcquireOutcome::Validation;
        };
        let wrap = |frame: wgpu::SurfaceTexture| -> Option<WgpuSurfaceFrame> {
            let view = match self.device.with_error_scope(|| {
                frame
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default())
            }) {
                Ok(view) => view,
                Err(_) => {
                    let _ = self.device.with_error_scope(|| drop(frame));
                    return None;
                }
            };
            let (tex_id, view_id) = self
                .device
                .adopt_surface_texture(frame.texture.clone(), view);
            Some(WgpuSurfaceFrame {
                device: self.device.clone(),
                frame: Some(frame),
                tex_id,
                view_id,
            })
        };
        match acquired {
            wgpu::CurrentSurfaceTexture::Success(frame) => {
                wrap(frame).map_or(AcquireOutcome::Validation, AcquireOutcome::Ok)
            }
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                wrap(frame).map_or(AcquireOutcome::Validation, AcquireOutcome::Suboptimal)
            }
            wgpu::CurrentSurfaceTexture::Timeout => AcquireOutcome::Timeout,
            wgpu::CurrentSurfaceTexture::Occluded => AcquireOutcome::Occluded,
            wgpu::CurrentSurfaceTexture::Outdated => AcquireOutcome::Outdated,
            wgpu::CurrentSurfaceTexture::Lost => AcquireOutcome::DeviceLost,
            wgpu::CurrentSurfaceTexture::Validation => AcquireOutcome::Validation,
        }
    }

    fn frame_handles(&self, frame: &Self::Frame) -> (TextureId, TextureViewId) {
        (frame.tex_id, frame.view_id)
    }

    fn present(
        &mut self,
        mut frame: Self::Frame,
        _params: PresentParams<'_>,
    ) -> Result<(), GpuError> {
        // 过渡 `wgpu` 后端使用 `FLIP_DISCARD`，忽略 `dirty_rects`；原生 `zenui-dx12` 执行精确 `Present1`。
        // 经 `frame.device` 销毁句柄并呈现，避免期间 `configure` 切换设备后在错误句柄表上释放。
        frame.device.destroy_texture_view(frame.view_id);
        frame.device.destroy_texture(frame.tex_id);
        if let Some(surface_tex) = frame.frame.take() {
            frame.device.with_error_scope(|| {
                frame.device.wgpu_queue().present(surface_tex);
            })?;
        }
        Ok(())
    }

    fn supports_color_space(&self, color_space: ColorSpace) -> bool {
        color_space == ColorSpace::LegacySrgb8
    }
}
