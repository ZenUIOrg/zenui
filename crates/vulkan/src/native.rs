//! Linux Vulkan 1.3 Dynamic Rendering、Timeline Semaphore 与离线 SPIR-V 后端实现（`#[cfg(target_os = "linux")]`）。
//!
//! 关键不变量：
//! - 严格全局锁序：`queue_submit_lock < state < core.pool_lock < core.map_lock`；
//! - 全部底层 Vulkan 资源经 `Arc<Vk*Obj>` 钉扎至视图、绑定组、命令录制器与在途提交队列，
//!   `destroy_*` 立即更新 `live_resource_counts()` 并在锁外降引用计数，零单线程/并发 UAF；
//! - 全部 `vkQueueSubmit2` 经 `queue_submit_lock` 串行化递增时间线信号量，并仅在提交成功后原子更新图像布局。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ash::vk;
use zenui_gpu::{
    BackendCapabilities, BindGroupDescriptor, BindGroupId, BindSlotLayoutId, BufferDescriptor,
    BufferId, BufferUsages, ComputePipelineDescriptor, ComputePipelineId, DeviceEpoch,
    DeviceRequest, Extent3d, ExternalTextureDesc, ExternalTextureHandle, GpuAdapterInfo, GpuError,
    LiveResourceCounts, PsoCachePolicy, ReadbackPixels, RenderBackend, RenderDevice,
    RenderPipelineDescriptor, RenderPipelineId, RenderPipelineLimits, SamplerDescriptor, SamplerId,
    StaticBindLayoutDescriptor, TextureCopyOrigin, TextureDataLayout, TextureDescriptor,
    TextureDimension, TextureFormat, TextureId, TextureUsages, TextureViewDescriptor,
    TextureViewId, TransientPoolStats, TransientResourceRole, UploadRingSlice,
    canonicalize_bind_slot_layout, mip_extent, validate_readback_buffer,
    validate_stage_upload_slice, validate_texture_view_descriptor, validate_write_buffer,
};

use crate::native_conv::{
    to_vk_address_mode, to_vk_descriptor_type, to_vk_filter, to_vk_format, to_vk_image_aspect,
    to_vk_mipmap_mode, to_vk_shader_stages,
};
use crate::native_init::init_vulkan_device_handles;
use crate::native_recorder::{VulkanCommandBuffer, VulkanCommandRecorder};
use crate::native_resources::{
    VkBindGroupObj, VkBufferObj, VkDeviceCore, VkImageObj, VkImageViewObj, VkInFlightSubmission,
    VkLayoutObj, VkPinnedResource, VkPipelineObj, VkSamplerObj,
};

static NEXT_VULKAN_EPOCH: AtomicU64 = AtomicU64::new(1);

/// 创建原生 [`VulkanDevice`] 的可选配置。
#[derive(Clone, Debug, Default)]
pub struct VulkanDeviceOptions {
    /// 磁盘 `VkPipelineCache` 策略。
    pub cache_policy: PsoCachePolicy,
    /// 可选磁盘缓存路径。
    pub cache_path: Option<PathBuf>,
    /// 离线着色器总包 SHA-256。
    pub shader_bundle_sha256: [u8; 32],
}

/// 顶层 Linux Vulkan 1.3 后端入口。
#[derive(Clone, Debug, Default)]
pub struct VulkanBackend {
    options: VulkanDeviceOptions,
}

impl VulkanBackend {
    /// 使用默认选项创建 Vulkan 1.3 后端。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 使用显式管线缓存选项创建 Vulkan 1.3 后端。
    #[must_use]
    pub fn with_options(options: VulkanDeviceOptions) -> Self {
        Self { options }
    }
}

impl RenderBackend for VulkanBackend {
    type Device = VulkanDevice;

    fn name(&self) -> &'static str {
        "vulkan"
    }

    fn create_headless_device(&self, request: &DeviceRequest) -> Result<Self::Device, GpuError> {
        VulkanDevice::new(request, &self.options)
    }
}

struct VulkanDeviceState {
    buffers: HashMap<u64, Arc<VkBufferObj>>,
    images: HashMap<u64, Arc<VkImageObj>>,
    image_views: HashMap<u64, Arc<VkImageViewObj>>,
    samplers: HashMap<u64, Arc<VkSamplerObj>>,
    bind_slot_layouts: HashMap<u64, Arc<VkLayoutObj>>,
    bind_groups: HashMap<u64, Arc<VkBindGroupObj>>,
    render_pipelines: HashMap<u64, Arc<VkPipelineObj>>,
    compute_pipelines: HashMap<u64, Arc<VkPipelineObj>>,
    external_textures: HashMap<u64, (ExternalTextureHandle, ExternalTextureDesc)>,
    upload_ring_buffers: HashSet<u64>,
    in_flight_submissions: VecDeque<VkInFlightSubmission>,
    transient_stats: TransientPoolStats,
    last_signaled_fence: u64,
}

struct VulkanDeviceInner {
    epoch: DeviceEpoch,
    core: Arc<VkDeviceCore>,
    physical_device: vk::PhysicalDevice,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    min_ubo_align: u64,
    min_ssbo_align: u64,
    max_buffer_size: u64,
    max_uniform_buffer_range: u64,
    max_storage_buffer_range: u64,
    max_bound_descriptor_sets: usize,
    max_color_attachments: usize,
    max_vertex_input_bindings: usize,
    max_vertex_input_attributes: u32,
    max_vertex_input_stride: u64,
    max_vertex_attr_offset: u64,
    max_compute_workgroup_count: [u32; 3],
    max_viewport_dimensions: [u32; 2],
    max_framebuffer_dimensions: [u32; 2],
    viewport_bounds_range: [f32; 2],
    independent_blend: bool,
    adapter_info: GpuAdapterInfo,
    capabilities: BackendCapabilities,
    adapter_luid: Option<u64>,
    next_id: AtomicU64,
    queue_submit_lock: Mutex<()>,
    state: Mutex<VulkanDeviceState>,
}

impl Drop for VulkanDeviceInner {
    fn drop(&mut self) {
        // SAFETY: 等待全部队列提交完成后再集中释放命令缓冲与表内资源引用；锁均在对象析构前释放避免重入死锁。
        unsafe {
            let _ = self.core.device.device_wait_idle();
        }
        let extracted = self.state.lock().ok().map(|mut st| {
            (
                std::mem::take(&mut st.in_flight_submissions),
                std::mem::take(&mut st.render_pipelines),
                std::mem::take(&mut st.compute_pipelines),
                std::mem::take(&mut st.bind_groups),
                std::mem::take(&mut st.bind_slot_layouts),
                std::mem::take(&mut st.samplers),
                std::mem::take(&mut st.image_views),
                std::mem::take(&mut st.images),
                std::mem::take(&mut st.buffers),
            )
        });
        if let Some((
            in_flight,
            render_pipelines,
            compute_pipelines,
            bind_groups,
            bind_slot_layouts,
            samplers,
            image_views,
            images,
            buffers,
        )) = extracted
        {
            let cbs: Vec<vk::CommandBuffer> = in_flight
                .iter()
                .flat_map(|s| s.cbs.iter().copied())
                .collect();
            if !cbs.is_empty() {
                let _pool = self
                    .core
                    .pool_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                // SAFETY: `device_wait_idle` 已完成，批量归还全部在途命令缓冲。
                unsafe {
                    self.core
                        .device
                        .free_command_buffers(self.core.command_pool, &cbs);
                }
            }
            drop(in_flight);
            drop(render_pipelines);
            drop(compute_pipelines);
            drop(bind_groups);
            drop(bind_slot_layouts);
            drop(samplers);
            drop(image_views);
            drop(images);
            drop(buffers);
        }
    }
}

/// 线程安全共享的原生 Linux Vulkan 1.3 设备句柄。
#[derive(Clone)]
pub struct VulkanDevice {
    inner: Arc<VulkanDeviceInner>,
}

impl VulkanDevice {
    fn new(request: &DeviceRequest, options: &VulkanDeviceOptions) -> Result<Self, GpuError> {
        let h = init_vulkan_device_handles(request, options)?;
        let epoch = DeviceEpoch::new(NEXT_VULKAN_EPOCH.fetch_add(1, Ordering::Relaxed))
            .expect("vulkan epoch non-zero");
        let core = Arc::new(VkDeviceCore {
            _entry: h.entry,
            instance: h.instance,
            device: h.device,
            queue: h.queue,
            command_pool: h.command_pool,
            descriptor_pool: h.descriptor_pool,
            pipeline_cache: h.pipeline_cache,
            cache_persist: h.cache_persist,
            timeline_sem: h.timeline_sem,
            pool_lock: Mutex::new(()),
            map_lock: Mutex::new(()),
        });

        Ok(Self {
            inner: Arc::new(VulkanDeviceInner {
                epoch,
                core,
                physical_device: h.physical_device,
                mem_props: h.mem_props,
                min_ubo_align: h.min_ubo_align,
                min_ssbo_align: h.min_ssbo_align,
                max_buffer_size: h.max_buffer_size,
                max_uniform_buffer_range: h.max_uniform_buffer_range,
                max_storage_buffer_range: h.max_storage_buffer_range,
                max_bound_descriptor_sets: h.max_bound_descriptor_sets,
                max_color_attachments: h.max_color_attachments,
                max_vertex_input_bindings: h.max_vertex_input_bindings,
                max_vertex_input_attributes: h.max_vertex_input_attributes,
                max_vertex_input_stride: h.max_vertex_input_stride,
                max_vertex_attr_offset: h.max_vertex_attr_offset,
                max_compute_workgroup_count: h.max_compute_workgroup_count,
                max_viewport_dimensions: h.max_viewport_dimensions,
                max_framebuffer_dimensions: h.max_framebuffer_dimensions,
                viewport_bounds_range: h.viewport_bounds_range,
                independent_blend: h.independent_blend,
                adapter_info: h.adapter_info,
                capabilities: h.capabilities,
                adapter_luid: h.adapter_luid,
                next_id: AtomicU64::new(1),
                queue_submit_lock: Mutex::new(()),
                state: Mutex::new(VulkanDeviceState {
                    buffers: HashMap::new(),
                    images: HashMap::new(),
                    image_views: HashMap::new(),
                    samplers: HashMap::new(),
                    bind_slot_layouts: HashMap::new(),
                    bind_groups: HashMap::new(),
                    render_pipelines: HashMap::new(),
                    compute_pipelines: HashMap::new(),
                    external_textures: HashMap::new(),
                    upload_ring_buffers: HashSet::new(),
                    in_flight_submissions: VecDeque::new(),
                    transient_stats: TransientPoolStats::default(),
                    last_signaled_fence: 0,
                }),
            }),
        })
    }

    pub(crate) fn core_arc(&self) -> Arc<VkDeviceCore> {
        self.inner.core.clone()
    }

    pub(crate) fn raw_instance(&self) -> &ash::Instance {
        &self.inner.core.instance
    }

    pub(crate) fn physical_device(&self) -> vk::PhysicalDevice {
        self.inner.physical_device
    }

    pub(crate) fn raw_device(&self) -> &ash::Device {
        &self.inner.core.device
    }

    pub(crate) fn independent_blend(&self) -> bool {
        self.inner.independent_blend
    }

    pub(crate) fn pipeline_cache(&self) -> vk::PipelineCache {
        self.inner.core.pipeline_cache
    }

    pub(crate) fn min_ubo_align(&self) -> u64 {
        self.inner.min_ubo_align
    }

    pub(crate) fn min_ssbo_align(&self) -> u64 {
        self.inner.min_ssbo_align
    }

    pub(crate) fn max_buffer_size(&self) -> u64 {
        self.inner.max_buffer_size
    }

    pub(crate) fn max_uniform_buffer_range(&self) -> u64 {
        self.inner.max_uniform_buffer_range
    }

    pub(crate) fn max_storage_buffer_range(&self) -> u64 {
        self.inner.max_storage_buffer_range
    }

    pub(crate) fn max_bound_descriptor_sets(&self) -> usize {
        self.inner.max_bound_descriptor_sets
    }

    pub(crate) fn max_color_attachments(&self) -> usize {
        self.inner.max_color_attachments
    }

    pub(crate) fn max_vertex_input_bindings(&self) -> u32 {
        self.inner.max_vertex_input_bindings as u32
    }

    pub(crate) fn max_compute_workgroup_count(&self) -> [u32; 3] {
        self.inner.max_compute_workgroup_count
    }

    pub(crate) fn max_viewport_dimensions(&self) -> [u32; 2] {
        self.inner.max_viewport_dimensions
    }

    pub(crate) fn max_framebuffer_dimensions(&self) -> [u32; 2] {
        self.inner.max_framebuffer_dimensions
    }

    pub(crate) fn viewport_bounds_range(&self) -> [f32; 2] {
        self.inner.viewport_bounds_range
    }

    pub(crate) fn render_pipeline_limits(&self) -> RenderPipelineLimits {
        RenderPipelineLimits {
            max_bind_groups: self.inner.max_bound_descriptor_sets,
            max_root_constants_bytes: self.inner.capabilities.max_root_constants_bytes,
            max_color_targets: self.inner.max_color_attachments,
            max_vertex_buffers: self.inner.max_vertex_input_bindings,
            max_vertex_stride: self.inner.max_vertex_input_stride,
            max_vertex_location: self.inner.max_vertex_input_attributes,
            max_vertex_attr_offset: self.inner.max_vertex_attr_offset,
            dual_source_blending: self.inner.capabilities.dual_source_blending,
        }
    }

    pub(crate) fn lock_queue_submit(&self) -> MutexGuard<'_, ()> {
        self.inner
            .queue_submit_lock
            .lock()
            .expect("vulkan queue lock")
    }

    fn alloc_raw_id(&self) -> u64 {
        self.inner.next_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn find_memory_type(
        &self,
        type_bits: u32,
        required: vk::MemoryPropertyFlags,
    ) -> Result<u32, GpuError> {
        for i in 0..self.inner.mem_props.memory_type_count {
            let mt = self.inner.mem_props.memory_types[i as usize];
            if (type_bits & (1u32 << i)) != 0 && mt.property_flags.contains(required) {
                return Ok(i);
            }
        }
        Err(GpuError::OutOfMemory {
            message: format!(
                "no Vulkan memory type matching bits 0x{type_bits:x} flags {required:?}"
            ),
        })
    }

    pub(crate) fn allocate_command_buffer(&self) -> Result<vk::CommandBuffer, GpuError> {
        let info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.inner.core.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let cb =
            {
                let _pool = self.inner.core.pool_lock.lock().expect("vulkan pool lock");
                // SAFETY: `pool_lock` 满足命令池外部同步要求，单缓冲分配由提交或 `Drop` 回收。
                let cbs = unsafe { self.inner.core.device.allocate_command_buffers(&info) }
                    .map_err(|e| GpuError::OutOfMemory {
                        message: format!("vkAllocateCommandBuffers failed: {e}"),
                    })?;
                cbs[0]
            };
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: 刚分配的命令缓冲处于初始态且归调用方独占。
        unsafe { self.inner.core.device.begin_command_buffer(cb, &begin) }.map_err(|e| {
            self.free_unused_command_buffer(cb);
            GpuError::Validation {
                message: format!("vkBeginCommandBuffer failed: {e}"),
            }
        })?;
        Ok(cb)
    }

    pub(crate) fn free_unused_command_buffer(&self, cb: vk::CommandBuffer) {
        let _pool = self.inner.core.pool_lock.lock().expect("vulkan pool lock");
        // SAFETY: `pool_lock` 串行化命令池释放，未提交命令缓冲归还至其所属命令池。
        unsafe {
            self.inner
                .core
                .device
                .free_command_buffers(self.inner.core.command_pool, &[cb]);
        }
    }

    pub(crate) fn allocate_descriptor_set(
        &self,
        layout: vk::DescriptorSetLayout,
    ) -> Result<vk::DescriptorSet, GpuError> {
        let layouts = [layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.inner.core.descriptor_pool)
            .set_layouts(&layouts);
        let _pool = self.inner.core.pool_lock.lock().expect("vulkan pool lock");
        // SAFETY: `pool_lock` 串行化描述符池访问，描述符集布局有效。
        let sets =
            unsafe { self.inner.core.device.allocate_descriptor_sets(&info) }.map_err(|e| {
                GpuError::OutOfMemory {
                    message: format!("vkAllocateDescriptorSets failed: {e}"),
                }
            })?;
        Ok(sets[0])
    }

    pub(crate) fn reclaim_completed(&self) {
        // SAFETY: 查询已启用的 Timeline Semaphore 当前完成值。
        let Ok(done) = (unsafe {
            self.inner
                .core
                .device
                .get_semaphore_counter_value(self.inner.core.timeline_sem)
        }) else {
            return;
        };
        let mut finished = Vec::new();
        {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            while st
                .in_flight_submissions
                .front()
                .is_some_and(|s| s.fence_val <= done)
            {
                if let Some(sub) = st.in_flight_submissions.pop_front() {
                    finished.push(sub);
                }
            }
        }
        if !finished.is_empty() {
            let cbs: Vec<vk::CommandBuffer> = finished
                .iter()
                .flat_map(|s| s.cbs.iter().copied())
                .collect();
            {
                let _pool = self.inner.core.pool_lock.lock().expect("vulkan pool lock");
                // SAFETY: 这些命令缓冲对应的 Timeline 值均已完成，不再被 GPU 使用。
                unsafe {
                    self.inner
                        .core
                        .device
                        .free_command_buffers(self.inner.core.command_pool, &cbs);
                }
            }
            // 在完全释放 `state` 与 `pool_lock` 后再释放钉扎资源，确保 `VkBindGroupObj::drop` 获取 `pool_lock` 零死锁。
            drop(finished);
        }
    }

    pub(crate) fn submit_cb_locked(
        &self,
        _queue_guard: &MutexGuard<'_, ()>,
        cb: vk::CommandBuffer,
        initial_layouts: Vec<(Arc<VkImageObj>, vk::ImageLayout)>,
        final_layouts: Vec<(Arc<VkImageObj>, vk::ImageLayout)>,
        kept_alive: Vec<VkPinnedResource>,
    ) -> Result<u64, GpuError> {
        let mut fixups = Vec::new();
        for (img, expected) in initial_layouts {
            let actual = img.committed_layout();
            if actual != expected {
                fixups.push((img, actual, expected));
            }
        }
        let mut cbs = Vec::with_capacity(if fixups.is_empty() { 1 } else { 2 });
        if !fixups.is_empty() {
            let prologue_cb = match self.allocate_command_buffer() {
                Ok(p) => p,
                Err(err) => {
                    self.free_unused_command_buffer(cb);
                    return Err(err);
                }
            };
            let barriers: Vec<vk::ImageMemoryBarrier2<'_>> = fixups
                .iter()
                .map(|(img, actual, expected)| {
                    vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                        .src_access_mask(
                            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                        )
                        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                        .dst_access_mask(
                            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                        )
                        .old_layout(*actual)
                        .new_layout(*expected)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(img.image)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: to_vk_image_aspect(img.meta.format),
                            base_mip_level: 0,
                            level_count: vk::REMAINING_MIP_LEVELS,
                            base_array_layer: 0,
                            layer_count: vk::REMAINING_ARRAY_LAYERS,
                        })
                })
                .collect();
            let dep = vk::DependencyInfo::default().image_memory_barriers(&barriers);
            // SAFETY: 持有 `queue_submit_lock` 保证 `actual` 与设备实态一致，各图像经 `Arc` 钉扎存活。
            let end_res = unsafe {
                self.inner
                    .core
                    .device
                    .cmd_pipeline_barrier2(prologue_cb, &dep);
                self.inner.core.device.end_command_buffer(prologue_cb)
            };
            if let Err(e) = end_res {
                self.free_unused_command_buffer(prologue_cb);
                self.free_unused_command_buffer(cb);
                return Err(GpuError::Validation {
                    message: format!("vkEndCommandBuffer(prologue) failed: {e}"),
                });
            }
            cbs.push(prologue_cb);
        }
        cbs.push(cb);

        let next_val = {
            let st = self.inner.state.lock().expect("vulkan state lock");
            let Some(val) = st.last_signaled_fence.checked_add(1) else {
                drop(st);
                for b in cbs {
                    self.free_unused_command_buffer(b);
                }
                return Err(GpuError::FenceFailed {
                    message: String::from("Vulkan timeline semaphore value overflow"),
                });
            };
            val
        };
        let cb_infos: Vec<vk::CommandBufferSubmitInfo<'_>> = cbs
            .iter()
            .map(|&b| vk::CommandBufferSubmitInfo::default().command_buffer(b))
            .collect();
        let sig_infos = [vk::SemaphoreSubmitInfo::default()
            .semaphore(self.inner.core.timeline_sem)
            .value(next_val)
            .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
        let submit = vk::SubmitInfo2::default()
            .command_buffer_infos(&cb_infos)
            .signal_semaphore_infos(&sig_infos);
        // SAFETY: 调用方已持有 `queue_submit_lock`，前置布局修补缓冲与主缓冲在同一次提交内原子有序执行，`synchronization2` 已启用。
        let res = unsafe {
            self.inner.core.device.queue_submit2(
                self.inner.core.queue,
                &[submit],
                vk::Fence::null(),
            )
        };
        if let Err(e) = res {
            for b in cbs {
                self.free_unused_command_buffer(b);
            }
            return Err(GpuError::DeviceLost {
                message: format!("vkQueueSubmit2 failed: {e}"),
            });
        }
        {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.last_signaled_fence = next_val;
            for (img, lay) in final_layouts {
                img.store_committed_layout(lay);
            }
            st.in_flight_submissions.push_back(VkInFlightSubmission {
                fence_val: next_val,
                cbs,
                _kept_alive: kept_alive,
            });
        }
        Ok(next_val)
    }

    pub(crate) fn submit_cb_returning_fence(
        &self,
        cb: vk::CommandBuffer,
        initial_layouts: Vec<(Arc<VkImageObj>, vk::ImageLayout)>,
        final_layouts: Vec<(Arc<VkImageObj>, vk::ImageLayout)>,
        kept_alive: Vec<VkPinnedResource>,
    ) -> Result<u64, GpuError> {
        let fence = {
            let guard = self.lock_queue_submit();
            self.submit_cb_locked(&guard, cb, initial_layouts, final_layouts, kept_alive)?
        };
        self.reclaim_completed();
        Ok(fence)
    }

    pub(crate) fn wait_fence_raw(&self, target: u64, timeout_ms: u32) -> Result<bool, GpuError> {
        if target == 0 {
            return Ok(true);
        }
        // SAFETY: 快速路径查询已启用的 Timeline Semaphore 当前完成值。
        let done = unsafe {
            self.inner
                .core
                .device
                .get_semaphore_counter_value(self.inner.core.timeline_sem)
        }
        .unwrap_or(0);
        if done >= target {
            return Ok(true);
        }
        let semaphores = [self.inner.core.timeline_sem];
        let vals = [target];
        let wait_info = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&vals);
        let timeout_ns = u64::from(timeout_ms).saturating_mul(1_000_000);
        // SAFETY: Timeline Semaphore 有效。
        match unsafe {
            self.inner
                .core
                .device
                .wait_semaphores(&wait_info, timeout_ns)
        } {
            Ok(()) => Ok(true),
            Err(vk::Result::TIMEOUT) => Ok(false),
            Err(e) => Err(GpuError::FenceFailed {
                message: format!("vkWaitSemaphores failed: {e}"),
            }),
        }
    }

    pub(crate) fn write_raw_buffer_obj(
        &self,
        obj: &VkBufferObj,
        offset: u64,
        data: &[u8],
    ) -> Result<(), GpuError> {
        if data.is_empty() {
            return Ok(());
        }
        let _map = self.inner.core.map_lock.lock().expect("vulkan map lock");
        // SAFETY: `obj` 经 `Arc` 钉扎存活，所有缓冲均为 `HOST_VISIBLE | HOST_COHERENT`，偏移与长度在界内且由 `map_lock` 串行化。
        unsafe {
            let ptr = self
                .inner
                .core
                .device
                .map_memory(
                    obj.memory,
                    offset,
                    data.len() as u64,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|e| GpuError::Validation {
                    message: format!("vkMapMemory failed: {e}"),
                })?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
            self.inner.core.device.unmap_memory(obj.memory);
        }
        Ok(())
    }

    pub(crate) fn write_raw_buffer_obj_padded(
        &self,
        obj: &VkBufferObj,
        data: &[u8],
        alloc_size: u64,
    ) -> Result<(), GpuError> {
        let len = usize::try_from(alloc_size).map_err(|_| GpuError::InvalidDescriptor {
            message: format!("Vulkan upload slice size {alloc_size} exceeds usize"),
        })?;
        let _map = self.inner.core.map_lock.lock().expect("vulkan map lock");
        // SAFETY: `obj` 经 `Arc` 钉扎存活且 `alloc_size <= obj.size`，写入数据后将尾部对齐填充清零。
        unsafe {
            let ptr = self
                .inner
                .core
                .device
                .map_memory(obj.memory, 0, alloc_size, vk::MemoryMapFlags::empty())
                .map_err(|e| GpuError::Validation {
                    message: format!("vkMapMemory(upload) failed: {e}"),
                })?;
            let dst = ptr.cast::<u8>();
            if !data.is_empty() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            }
            if len > data.len() {
                std::ptr::write_bytes(dst.add(data.len()), 0, len - data.len());
            }
            self.inner.core.device.unmap_memory(obj.memory);
        }
        Ok(())
    }

    pub(crate) fn read_raw_buffer_obj(
        &self,
        obj: &VkBufferObj,
        offset: u64,
        byte_len: usize,
    ) -> Result<Vec<u8>, GpuError> {
        if byte_len == 0 {
            return Ok(Vec::new());
        }
        let mut out = vec![0u8; byte_len];
        let _map = self.inner.core.map_lock.lock().expect("vulkan map lock");
        // SAFETY: `obj` 经 `Arc` 钉扎且 GPU 围栏已到达，`offset..offset+byte_len <= obj.size` 且由 `map_lock` 串行化。
        unsafe {
            let ptr = self
                .inner
                .core
                .device
                .map_memory(
                    obj.memory,
                    offset,
                    byte_len as u64,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|e| GpuError::ReadbackFailed {
                    message: format!("vkMapMemory(readback) failed: {e}"),
                })?;
            std::ptr::copy_nonoverlapping(ptr.cast::<u8>(), out.as_mut_ptr(), byte_len);
            self.inner.core.device.unmap_memory(obj.memory);
        }
        Ok(out)
    }

    pub(crate) fn get_buffer(&self, id: BufferId) -> Option<Arc<VkBufferObj>> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.buffers.get(&id.raw()).cloned()
    }

    pub(crate) fn get_image(&self, id: TextureId) -> Option<Arc<VkImageObj>> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.images.get(&id.raw()).cloned()
    }

    pub(crate) fn get_image_view(&self, id: TextureViewId) -> Option<Arc<VkImageViewObj>> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.image_views.get(&id.raw()).cloned()
    }

    pub(crate) fn get_sampler(&self, id: SamplerId) -> Option<Arc<VkSamplerObj>> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.samplers.get(&id.raw()).cloned()
    }

    pub(crate) fn get_bind_slot_layout(
        &self,
        id: BindSlotLayoutId,
    ) -> Result<Arc<VkLayoutObj>, GpuError> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.bind_slot_layouts
            .get(&id.raw())
            .cloned()
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan layout {}", id.raw()),
            })
    }

    pub(crate) fn collect_bind_slot_layouts(
        &self,
        ids: &[BindSlotLayoutId],
    ) -> Result<(Vec<vk::DescriptorSetLayout>, Vec<[u8; 32]>), GpuError> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let mut layouts = Vec::with_capacity(ids.len());
        let mut fps = Vec::with_capacity(ids.len());
        for id in ids {
            let l =
                st.bind_slot_layouts
                    .get(&id.raw())
                    .ok_or_else(|| GpuError::InvalidDescriptor {
                        message: format!("unknown Vulkan bind slot layout {}", id.raw()),
                    })?;
            layouts.push(l.layout);
            fps.push(l.fingerprint);
        }
        Ok((layouts, fps))
    }

    pub(crate) fn get_bind_group(&self, id: BindGroupId) -> Option<Arc<VkBindGroupObj>> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.bind_groups.get(&id.raw()).cloned()
    }

    pub(crate) fn get_render_pipeline(&self, id: RenderPipelineId) -> Option<Arc<VkPipelineObj>> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.render_pipelines.get(&id.raw()).cloned()
    }

    pub(crate) fn get_compute_pipeline(&self, id: ComputePipelineId) -> Option<Arc<VkPipelineObj>> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.compute_pipelines.get(&id.raw()).cloned()
    }

    pub(crate) fn insert_buffer(&self, obj: Arc<VkBufferObj>) -> BufferId {
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.buffers.insert(id, obj);
        BufferId::from_raw(id).expect("non-zero id")
    }

    pub(crate) fn insert_image(&self, obj: Arc<VkImageObj>) -> TextureId {
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.images.insert(id, obj);
        TextureId::from_raw(id).expect("non-zero id")
    }

    pub(crate) fn insert_bind_group(&self, obj: Arc<VkBindGroupObj>) -> BindGroupId {
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.bind_groups.insert(id, obj);
        BindGroupId::from_raw(id).expect("non-zero id")
    }

    pub(crate) fn insert_render_pipeline(&self, obj: Arc<VkPipelineObj>) -> RenderPipelineId {
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.render_pipelines.insert(id, obj);
        RenderPipelineId::from_raw(id).expect("non-zero id")
    }

    pub(crate) fn insert_compute_pipeline(&self, obj: Arc<VkPipelineObj>) -> ComputePipelineId {
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.compute_pipelines.insert(id, obj);
        ComputePipelineId::from_raw(id).expect("non-zero id")
    }
}

impl RenderDevice for VulkanDevice {
    type CommandBuffer = VulkanCommandBuffer;
    type Recorder = VulkanCommandRecorder;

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
        self.create_buffer_impl(desc)
    }

    fn destroy_buffer(&self, id: BufferId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.upload_ring_buffers.remove(&id.raw());
            st.buffers.remove(&id.raw())
        };
        drop(removed);
        self.reclaim_completed();
    }

    fn write_buffer(&self, buffer: BufferId, offset: u64, data: &[u8]) -> Result<(), GpuError> {
        let obj = self
            .get_buffer(buffer)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan buffer {}", buffer.raw()),
            })?;
        if validate_write_buffer(obj.size, obj.usage, offset, data.len())? {
            return Ok(());
        }
        {
            let _queue_guard = self.lock_queue_submit();
            let last = self
                .inner
                .state
                .lock()
                .expect("vulkan state lock")
                .last_signaled_fence;
            if last > 0 && !self.wait_fence_raw(last, 10_000)? {
                return Err(GpuError::FenceFailed {
                    message: String::from(
                        "Vulkan write_buffer timed out waiting for in-flight GPU work",
                    ),
                });
            }
            self.write_raw_buffer_obj(&obj, offset, data)?;
        }
        self.reclaim_completed();
        Ok(())
    }

    fn stage_upload_slice(&self, alignment: u64, data: &[u8]) -> Result<UploadRingSlice, GpuError> {
        let alloc_size =
            validate_stage_upload_slice(alignment, data.len(), self.max_buffer_size())?;
        let usage = BufferUsages::UNIFORM
            | BufferUsages::VERTEX
            | BufferUsages::INDEX
            | BufferUsages::STORAGE
            | BufferUsages::COPY_SRC
            | BufferUsages::COPY_DST;
        let obj = self.create_raw_buffer_obj(alloc_size, usage)?;
        self.write_raw_buffer_obj_padded(&obj, data, alloc_size)?;
        let id = self.insert_buffer(obj);
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.upload_ring_buffers.insert(id.raw());
        Ok(UploadRingSlice {
            buffer: id,
            offset: 0,
            size: data.len() as u64,
        })
    }

    fn reset_upload_ring(&self) {
        let ids = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            std::mem::take(&mut st.upload_ring_buffers)
        };
        for raw in ids {
            if let Some(id) = BufferId::from_raw(raw) {
                self.destroy_buffer(id);
            }
        }
    }

    fn create_texture(&self, desc: &TextureDescriptor<'_>) -> Result<TextureId, GpuError> {
        self.create_texture_impl(desc)
    }

    fn create_texture_view(
        &self,
        texture: TextureId,
        desc: &TextureViewDescriptor<'_>,
    ) -> Result<TextureViewId, GpuError> {
        let img = self
            .get_image(texture)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan texture {}", texture.raw()),
            })?;
        let (format, view_dim, base_mip_level, mip_level_count) =
            validate_texture_view_descriptor(&img.meta, desc)?;
        let view_type = match view_dim {
            TextureDimension::D2 => vk::ImageViewType::TYPE_2D,
            TextureDimension::D3 => vk::ImageViewType::TYPE_3D,
        };
        let info = vk::ImageViewCreateInfo::default()
            .image(img.image)
            .view_type(view_type)
            .format(to_vk_format(format))
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: to_vk_image_aspect(format),
                base_mip_level,
                level_count: mip_level_count,
                base_array_layer: 0,
                layer_count: 1,
            });
        // SAFETY: 底层图像经 `Arc` 钉扎存活且格式/维度/mip 范围已通过统一校验。
        let view =
            unsafe { self.inner.core.device.create_image_view(&info, None) }.map_err(|e| {
                GpuError::Validation {
                    message: format!("vkCreateImageView failed: {e}"),
                }
            })?;
        let obj = Arc::new(VkImageViewObj {
            core: self.core_arc(),
            texture_id: texture,
            image: img,
            view,
            base_mip_level,
            mip_level_count,
        });
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.image_views.insert(id, obj);
        Ok(TextureViewId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_texture(&self, id: TextureId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.images.remove(&id.raw())
        };
        drop(removed);
        self.reclaim_completed();
    }

    fn destroy_texture_view(&self, id: TextureViewId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.image_views.remove(&id.raw())
        };
        drop(removed);
        self.reclaim_completed();
    }

    fn texture_view_info(&self, view: TextureViewId) -> Option<(TextureFormat, u32, u32)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let v = st.image_views.get(&view.raw())?;
        // 拒绝游离视图（底层纹理句柄已从设备表销毁）。
        if !st.images.contains_key(&v.texture_id.raw()) {
            return None;
        }
        let ext = mip_extent(&v.image.meta, v.base_mip_level);
        Some((v.image.meta.format, ext.width, ext.height))
    }

    fn texture_view_mip_levels(&self, view: TextureViewId) -> Option<u32> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let v = st.image_views.get(&view.raw())?;
        if !st.images.contains_key(&v.texture_id.raw()) {
            return None;
        }
        Some(v.mip_level_count)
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
        let info = vk::SamplerCreateInfo::default()
            .mag_filter(to_vk_filter(desc.mag_filter))
            .min_filter(to_vk_filter(desc.min_filter))
            .mipmap_mode(to_vk_mipmap_mode(desc.mipmap_filter))
            .address_mode_u(to_vk_address_mode(desc.address_mode_u))
            .address_mode_v(to_vk_address_mode(desc.address_mode_v))
            .address_mode_w(to_vk_address_mode(desc.address_mode_w))
            .max_lod(vk::LOD_CLAMP_NONE);
        // SAFETY: 逻辑设备有效。
        let sampler =
            unsafe { self.inner.core.device.create_sampler(&info, None) }.map_err(|e| {
                GpuError::OutOfMemory {
                    message: format!("vkCreateSampler failed: {e}"),
                }
            })?;
        let obj = Arc::new(VkSamplerObj {
            core: self.core_arc(),
            sampler,
        });
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.samplers.insert(id, obj);
        Ok(SamplerId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_sampler(&self, id: SamplerId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.samplers.remove(&id.raw())
        };
        drop(removed);
        self.reclaim_completed();
    }

    fn create_bind_slot_layout(
        &self,
        desc: &StaticBindLayoutDescriptor<'_>,
    ) -> Result<BindSlotLayoutId, GpuError> {
        let (sorted, fingerprint) = canonicalize_bind_slot_layout(desc.entries)?;
        let bindings: Vec<vk::DescriptorSetLayoutBinding<'_>> = sorted
            .iter()
            .map(|e| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(e.binding)
                    .descriptor_type(to_vk_descriptor_type(e.kind))
                    .descriptor_count(1)
                    .stage_flags(to_vk_shader_stages(e.visibility))
            })
            .collect();
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        // SAFETY: 逻辑设备有效。
        let layout = unsafe {
            self.inner
                .core
                .device
                .create_descriptor_set_layout(&info, None)
        }
        .map_err(|e| GpuError::Validation {
            message: format!("vkCreateDescriptorSetLayout failed: {e}"),
        })?;
        let obj = Arc::new(VkLayoutObj {
            core: self.core_arc(),
            layout,
            entries: sorted,
            fingerprint,
        });
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.bind_slot_layouts.insert(id, obj);
        Ok(BindSlotLayoutId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_bind_slot_layout(&self, id: BindSlotLayoutId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.bind_slot_layouts.remove(&id.raw())
        };
        drop(removed);
        self.reclaim_completed();
    }

    fn create_bind_group(&self, desc: &BindGroupDescriptor<'_>) -> Result<BindGroupId, GpuError> {
        self.create_bind_group_impl(desc)
    }

    fn destroy_bind_group(&self, id: BindGroupId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.bind_groups.remove(&id.raw())
        };
        drop(removed);
        self.reclaim_completed();
    }

    fn create_render_pipeline(
        &self,
        desc: &RenderPipelineDescriptor<'_>,
    ) -> Result<RenderPipelineId, GpuError> {
        self.create_render_pipeline_impl(desc)
    }

    fn destroy_render_pipeline(&self, id: RenderPipelineId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.render_pipelines.remove(&id.raw())
        };
        drop(removed);
        self.reclaim_completed();
    }

    fn create_compute_pipeline(
        &self,
        desc: &ComputePipelineDescriptor<'_>,
    ) -> Result<ComputePipelineId, GpuError> {
        self.create_compute_pipeline_impl(desc)
    }

    fn destroy_compute_pipeline(&self, id: ComputePipelineId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.compute_pipelines.remove(&id.raw())
        };
        drop(removed);
        self.reclaim_completed();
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
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.transient_stats.active_textures = st.transient_stats.active_textures.saturating_add(1);
        Ok((tex, view))
    }

    fn release_transient_texture(&self, texture: TextureId, view: TextureViewId) {
        self.destroy_texture_view(view);
        self.destroy_texture(texture);
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.transient_stats.active_textures = st.transient_stats.active_textures.saturating_sub(1);
    }

    fn transient_pool_stats(&self) -> TransientPoolStats {
        self.inner
            .state
            .lock()
            .expect("vulkan state lock")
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
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.external_textures.insert(id, (handle, desc));
        Ok(handle)
    }

    fn unregister_external_texture(&self, handle: ExternalTextureHandle) {
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.external_textures.remove(&handle.id());
    }

    fn is_external_texture_valid(&self, handle: ExternalTextureHandle) -> bool {
        if handle.epoch() != self.inner.epoch {
            return false;
        }
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.external_textures
            .get(&handle.id())
            .is_some_and(|(h, _)| *h == handle)
    }

    fn create_command_recorder(&self, _label: Option<&str>) -> Self::Recorder {
        self.reclaim_completed();
        VulkanCommandRecorder::new(self.clone(), self.allocate_command_buffer())
    }

    fn finish_recorder(&self, recorder: Self::Recorder) -> Self::CommandBuffer {
        recorder.finish()
    }

    fn submit(&self, mut command_buffer: Self::CommandBuffer) -> Result<(), GpuError> {
        let payload = command_buffer.take_submission()?;
        let _ = self.submit_cb_returning_fence(
            payload.cb,
            payload.initial_layouts,
            payload.final_layouts,
            payload.kept_alive,
        )?;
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
        let obj = self
            .get_buffer(buffer)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan buffer {}", buffer.raw()),
            })?;
        let byte_len = validate_readback_buffer(obj.size, obj.usage, offset, size)?;
        if byte_len == 0 {
            return Ok(Vec::new());
        }
        let out = {
            let _queue_guard = self.lock_queue_submit();
            let last = self
                .inner
                .state
                .lock()
                .expect("vulkan state lock")
                .last_signaled_fence;
            if last > 0 && !self.wait_fence_raw(last, 10_000)? {
                return Err(GpuError::ReadbackFailed {
                    message: String::from("Vulkan readback_buffer fence wait timed out"),
                });
            }
            self.read_raw_buffer_obj(&obj, offset, byte_len)?
        };
        self.reclaim_completed();
        Ok(out)
    }

    fn signal_and_wait_fence(&self, timeout_ms: u32) -> Result<bool, GpuError> {
        let cb = self.allocate_command_buffer()?;
        // SAFETY: 结束空命令缓冲以便借 `queue_submit2` 触发 Timeline Semaphore 递增信号。
        if let Err(e) = unsafe { self.inner.core.device.end_command_buffer(cb) } {
            self.free_unused_command_buffer(cb);
            return Err(GpuError::FenceFailed {
                message: format!("vkEndCommandBuffer(fence) failed: {e}"),
            });
        }
        let target = self.submit_cb_returning_fence(cb, Vec::new(), Vec::new(), Vec::new())?;
        self.wait_fence(target, timeout_ms)
    }

    fn wait_fence(&self, target: u64, timeout_ms: u32) -> Result<bool, GpuError> {
        if target == 0 {
            return Ok(true);
        }
        let signaled = self
            .inner
            .state
            .lock()
            .expect("vulkan state lock")
            .last_signaled_fence;
        if signaled < target {
            return Ok(false);
        }
        let done = self.wait_fence_raw(target, timeout_ms)?;
        if done {
            self.reclaim_completed();
        }
        Ok(done)
    }

    fn adapter_luid(&self) -> Option<u64> {
        self.inner.adapter_luid
    }

    fn live_resource_counts(&self) -> LiveResourceCounts {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let buffers = st
            .buffers
            .keys()
            .filter(|k| !st.upload_ring_buffers.contains(*k))
            .count();
        LiveResourceCounts {
            buffers,
            textures: st.images.len(),
            texture_views: st.image_views.len(),
            samplers: st.samplers.len(),
            bind_slot_layouts: st.bind_slot_layouts.len(),
            bind_groups: st.bind_groups.len(),
            render_pipelines: st.render_pipelines.len(),
            compute_pipelines: st.compute_pipelines.len(),
            external_textures: st.external_textures.len(),
        }
    }
}
