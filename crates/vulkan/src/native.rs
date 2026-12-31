//! Linux Vulkan 1.3 Dynamic Rendering、Timeline Semaphore 与离线 SPIR-V 后端实现（`#[cfg(target_os = "linux")]`）。
//!
//! 关键不变量：
//! - `queue_submit_lock` 串行化全部 `vkQueueSubmit2` 与单调递增的 Timeline Semaphore 信号值，仅在提交成功后提交围栏值与图像布局；
//! - `pool_lock` 串行化命令池与描述符池分配/释放，`map_lock` 串行化宿主可见内存映射；
//! - 全部资源销毁经时间线围栏延迟回收队列退役，零在途资源提前释放，同时 `live_resource_counts()` 实时反映活跃资源数；
//! - `VkPipelineCache` 启动时按 `pipelineCacheUUID` + `PsoCacheKey` + SHA-256 验证加载并在 `Drop` 时原子写回（软件回退适配器绕过）。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ash::vk;
use zenui_gpu::{
    BackendCapabilities, BindGroupDescriptor, BindGroupId, BindSlotLayoutId, BufferDescriptor,
    BufferId, BufferUsages, ComputePipelineDescriptor, ComputePipelineId, DeviceEpoch,
    DeviceRequest, Extent3d, ExternalTextureDesc, ExternalTextureHandle, GpuAdapterInfo, GpuError,
    LiveResourceCounts, PsoCacheKey, PsoCachePolicy, ReadbackPixels, RenderBackend, RenderDevice,
    RenderPipelineDescriptor, RenderPipelineId, SamplerDescriptor, SamplerId,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, TextureCopyOrigin, TextureDataLayout,
    TextureDescriptor, TextureDimension, TextureFormat, TextureId, TextureViewDescriptor,
    TextureViewId, TransientPoolStats, TransientResourceRole, UploadRingSlice,
};

use crate::native_conv::{
    VkTexMeta, to_vk_address_mode, to_vk_buffer_usage, to_vk_descriptor_type, to_vk_filter,
    to_vk_format, to_vk_image_aspect, to_vk_image_usage, to_vk_mipmap_mode, to_vk_shader_stages,
};
use crate::native_init::init_vulkan_device_handles;
use crate::native_recorder::{VulkanCommandBuffer, VulkanCommandRecorder};
use crate::spirv::persist_vk_cache_atomic;

static NEXT_VULKAN_EPOCH: AtomicU64 = AtomicU64::new(1);

/// 创建原生 [`VulkanDevice`] 的可选配置。
#[derive(Clone, Debug)]
pub struct VulkanDeviceOptions {
    /// 磁盘 `VkPipelineCache` 策略。
    pub cache_policy: PsoCachePolicy,
    /// 可选磁盘缓存路径。
    pub cache_path: Option<PathBuf>,
    /// 离线着色器总包 SHA-256。
    pub shader_bundle_sha256: [u8; 32],
}

impl Default for VulkanDeviceOptions {
    fn default() -> Self {
        Self {
            cache_policy: PsoCachePolicy::default(),
            cache_path: None,
            shader_bundle_sha256: [0u8; 32],
        }
    }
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

pub(crate) struct VkPipelineCachePersist {
    pub(crate) path: PathBuf,
    pub(crate) uuid: [u8; 16],
    pub(crate) key: PsoCacheKey,
}

struct VkBufferEntry {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    size: u64,
    usage: BufferUsages,
}

struct VkImageEntry {
    image: vk::Image,
    memory: vk::DeviceMemory,
    meta: VkTexMeta,
    layout: vk::ImageLayout,
}

struct VkImageViewEntry {
    texture_id: TextureId,
    view: vk::ImageView,
}

struct VkLayoutEntry {
    layout: vk::DescriptorSetLayout,
    entries: Vec<StaticBindSlotEntry>,
}

#[derive(Clone)]
pub(crate) struct VkBindGroupEntry {
    pub(crate) set: vk::DescriptorSet,
    pub(crate) sampled_textures: Vec<TextureId>,
    pub(crate) ro_storage_buffers: Vec<BufferId>,
    pub(crate) rw_storage_buffers: Vec<BufferId>,
    pub(crate) dynamic_offset_count: usize,
}

pub(crate) struct VkPipelineEntry {
    pub(crate) pipeline: vk::Pipeline,
    pub(crate) layout: vk::PipelineLayout,
    pub(crate) root_constants_bytes: u32,
}

enum VkRetiredResource {
    Buffer(vk::Buffer, vk::DeviceMemory),
    Image(vk::Image, vk::DeviceMemory),
    ImageView(vk::ImageView),
    Sampler(vk::Sampler),
    DescriptorSetLayout(vk::DescriptorSetLayout),
    DescriptorSet(vk::DescriptorSet),
    Pipeline(vk::Pipeline, vk::PipelineLayout),
}

struct VulkanDeviceState {
    buffers: HashMap<u64, VkBufferEntry>,
    images: HashMap<u64, VkImageEntry>,
    image_views: HashMap<u64, VkImageViewEntry>,
    samplers: HashMap<u64, vk::Sampler>,
    bind_slot_layouts: HashMap<u64, VkLayoutEntry>,
    bind_groups: HashMap<u64, VkBindGroupEntry>,
    render_pipelines: HashMap<u64, VkPipelineEntry>,
    compute_pipelines: HashMap<u64, VkPipelineEntry>,
    external_textures: HashMap<u64, (ExternalTextureHandle, ExternalTextureDesc)>,
    upload_ring_buffers: Vec<BufferId>,
    in_flight_cmd_bufs: Vec<(u64, vk::CommandBuffer)>,
    retired: VecDeque<(u64, VkRetiredResource)>,
    transient_stats: TransientPoolStats,
    last_signaled_fence: u64,
}

struct VulkanDeviceInner {
    epoch: DeviceEpoch,
    _entry: ash::Entry,
    instance: ash::Instance,
    device: ash::Device,
    queue: vk::Queue,
    command_pool: vk::CommandPool,
    descriptor_pool: vk::DescriptorPool,
    pipeline_cache: vk::PipelineCache,
    cache_persist: Option<VkPipelineCachePersist>,
    timeline_sem: vk::Semaphore,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    min_ubo_align: u64,
    min_ssbo_align: u64,
    adapter_info: GpuAdapterInfo,
    capabilities: BackendCapabilities,
    adapter_luid: Option<u64>,
    next_id: AtomicU64,
    queue_submit_lock: Mutex<()>,
    pool_lock: Mutex<()>,
    map_lock: Mutex<()>,
    state: Mutex<VulkanDeviceState>,
}

/// 在 GPU 围栏已确认完成后实际销毁单条已退役 Vulkan 对象。
///
/// # Safety
/// 调用方必须确保不再有任何在途命令引用 `res`，且涉及描述符集释放时已持有外部同步锁或处于 `Drop`。
unsafe fn destroy_retired_resource(
    device: &ash::Device,
    descriptor_pool: vk::DescriptorPool,
    res: VkRetiredResource,
) {
    // SAFETY: 前置契约保证 GPU 不再访问该资源。
    unsafe {
        match res {
            VkRetiredResource::Buffer(b, m) => {
                device.destroy_buffer(b, None);
                device.free_memory(m, None);
            }
            VkRetiredResource::Image(i, m) => {
                device.destroy_image(i, None);
                device.free_memory(m, None);
            }
            VkRetiredResource::ImageView(v) => device.destroy_image_view(v, None),
            VkRetiredResource::Sampler(s) => device.destroy_sampler(s, None),
            VkRetiredResource::DescriptorSetLayout(l) => {
                device.destroy_descriptor_set_layout(l, None);
            }
            VkRetiredResource::DescriptorSet(s) => {
                let _ = device.free_descriptor_sets(descriptor_pool, &[s]);
            }
            VkRetiredResource::Pipeline(p, l) => {
                device.destroy_pipeline(p, None);
                device.destroy_pipeline_layout(l, None);
            }
        }
    }
}

impl Drop for VulkanDeviceInner {
    fn drop(&mut self) {
        // SAFETY: 销毁设备对象前同步等待所有队列命令完成，并在需要时持久化 `VkPipelineCache`，
        // 随后按 Vulkan 析构逆序释放活跃与退役资源。
        unsafe {
            let _ = self.device.device_wait_idle();
            if let Some(ref persist) = self.cache_persist
                && let Ok(blob) = self.device.get_pipeline_cache_data(self.pipeline_cache)
                && !blob.is_empty()
            {
                let _ = persist_vk_cache_atomic(&persist.path, persist.uuid, &persist.key, &blob);
            }
            if let Ok(mut st) = self.state.lock() {
                for (_, cb) in st.in_flight_cmd_bufs.drain(..) {
                    self.device.free_command_buffers(self.command_pool, &[cb]);
                }
                for (_, res) in st.retired.drain(..) {
                    destroy_retired_resource(&self.device, self.descriptor_pool, res);
                }
                for (_, p) in st.render_pipelines.drain() {
                    self.device.destroy_pipeline(p.pipeline, None);
                    self.device.destroy_pipeline_layout(p.layout, None);
                }
                for (_, p) in st.compute_pipelines.drain() {
                    self.device.destroy_pipeline(p.pipeline, None);
                    self.device.destroy_pipeline_layout(p.layout, None);
                }
                for (_, bg) in st.bind_groups.drain() {
                    let _ = self
                        .device
                        .free_descriptor_sets(self.descriptor_pool, &[bg.set]);
                }
                for (_, l) in st.bind_slot_layouts.drain() {
                    self.device.destroy_descriptor_set_layout(l.layout, None);
                }
                for (_, s) in st.samplers.drain() {
                    self.device.destroy_sampler(s, None);
                }
                for (_, v) in st.image_views.drain() {
                    self.device.destroy_image_view(v.view, None);
                }
                for (_, i) in st.images.drain() {
                    self.device.destroy_image(i.image, None);
                    self.device.free_memory(i.memory, None);
                }
                for (_, b) in st.buffers.drain() {
                    self.device.destroy_buffer(b.buffer, None);
                    self.device.free_memory(b.memory, None);
                }
            }
            self.device.destroy_semaphore(self.timeline_sem, None);
            self.device
                .destroy_pipeline_cache(self.pipeline_cache, None);
            self.device
                .destroy_descriptor_pool(self.descriptor_pool, None);
            self.device.destroy_command_pool(self.command_pool, None);
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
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

        Ok(Self {
            inner: Arc::new(VulkanDeviceInner {
                epoch,
                _entry: h.entry,
                instance: h.instance,
                device: h.device,
                queue: h.queue,
                command_pool: h.command_pool,
                descriptor_pool: h.descriptor_pool,
                pipeline_cache: h.pipeline_cache,
                cache_persist: h.cache_persist,
                timeline_sem: h.timeline_sem,
                mem_props: h.mem_props,
                min_ubo_align: h.min_ubo_align,
                min_ssbo_align: h.min_ssbo_align,
                adapter_info: h.adapter_info,
                capabilities: h.capabilities,
                adapter_luid: h.adapter_luid,
                next_id: AtomicU64::new(1),
                queue_submit_lock: Mutex::new(()),
                pool_lock: Mutex::new(()),
                map_lock: Mutex::new(()),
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
                    upload_ring_buffers: Vec::new(),
                    in_flight_cmd_bufs: Vec::new(),
                    retired: VecDeque::new(),
                    transient_stats: TransientPoolStats::default(),
                    last_signaled_fence: 0,
                }),
            }),
        })
    }

    pub(crate) fn raw_device(&self) -> &ash::Device {
        &self.inner.device
    }

    pub(crate) fn min_ubo_align(&self) -> u64 {
        self.inner.min_ubo_align
    }

    pub(crate) fn min_ssbo_align(&self) -> u64 {
        self.inner.min_ssbo_align
    }

    fn alloc_raw_id(&self) -> u64 {
        self.inner.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn find_memory_type(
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
            .command_pool(self.inner.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let cb = {
            let _pool = self.inner.pool_lock.lock().expect("vulkan pool lock");
            // SAFETY: `pool_lock` 满足命令池外部同步要求，单缓冲分配由提交或 `Drop` 回收。
            let cbs =
                unsafe { self.inner.device.allocate_command_buffers(&info) }.map_err(|e| {
                    GpuError::OutOfMemory {
                        message: format!("vkAllocateCommandBuffers failed: {e}"),
                    }
                })?;
            cbs[0]
        };
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: 刚分配的命令缓冲处于初始态且归调用方独占。
        unsafe { self.inner.device.begin_command_buffer(cb, &begin) }.map_err(|e| {
            self.free_unused_command_buffer(cb);
            GpuError::Validation {
                message: format!("vkBeginCommandBuffer failed: {e}"),
            }
        })?;
        Ok(cb)
    }

    pub(crate) fn free_unused_command_buffer(&self, cb: vk::CommandBuffer) {
        let _pool = self.inner.pool_lock.lock().expect("vulkan pool lock");
        // SAFETY: `pool_lock` 串行化命令池释放，未提交命令缓冲归还至其所属命令池。
        unsafe {
            self.inner
                .device
                .free_command_buffers(self.inner.command_pool, &[cb]);
        }
    }

    pub(crate) fn allocate_descriptor_set(
        &self,
        layout: vk::DescriptorSetLayout,
    ) -> Result<vk::DescriptorSet, GpuError> {
        let layouts = [layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.inner.descriptor_pool)
            .set_layouts(&layouts);
        let _pool = self.inner.pool_lock.lock().expect("vulkan pool lock");
        // SAFETY: `pool_lock` 串行化描述符池访问，描述符集布局有效。
        let sets = unsafe { self.inner.device.allocate_descriptor_sets(&info) }.map_err(|e| {
            GpuError::OutOfMemory {
                message: format!("vkAllocateDescriptorSets failed: {e}"),
            }
        })?;
        Ok(sets[0])
    }

    fn retire_or_destroy(&self, res: VkRetiredResource) {
        let fence = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            let f = st.last_signaled_fence;
            if f > 0 {
                st.retired.push_back((f, res));
                f
            } else {
                0
            }
        };
        if fence == 0 {
            let _pool = self.inner.pool_lock.lock().expect("vulkan pool lock");
            // SAFETY: 尚未提交任何 GPU 工作，资源可安全立即销毁。
            unsafe {
                destroy_retired_resource(&self.inner.device, self.inner.descriptor_pool, res);
            }
        } else {
            self.reclaim_completed();
        }
    }

    fn reclaim_completed(&self) {
        // SAFETY: 查询已启用的 Timeline Semaphore 当前完成值。
        let Ok(done) = (unsafe {
            self.inner
                .device
                .get_semaphore_counter_value(self.inner.timeline_sem)
        }) else {
            return;
        };
        let mut to_free_cbs = Vec::new();
        let mut to_destroy = Vec::new();
        {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            let mut i = 0;
            while i < st.in_flight_cmd_bufs.len() {
                if st.in_flight_cmd_bufs[i].0 <= done {
                    let (_, cb) = st.in_flight_cmd_bufs.swap_remove(i);
                    to_free_cbs.push(cb);
                } else {
                    i += 1;
                }
            }
            while st.retired.front().is_some_and(|(f, _)| *f <= done) {
                if let Some((_, res)) = st.retired.pop_front() {
                    to_destroy.push(res);
                }
            }
        }
        if !to_free_cbs.is_empty() || !to_destroy.is_empty() {
            let _pool = self.inner.pool_lock.lock().expect("vulkan pool lock");
            if !to_free_cbs.is_empty() {
                // SAFETY: 这些命令缓冲对应的 Timeline 值均已完成，不再被 GPU 使用。
                unsafe {
                    self.inner
                        .device
                        .free_command_buffers(self.inner.command_pool, &to_free_cbs);
                }
            }
            for res in to_destroy {
                // SAFETY: 这些退役资源的围栏值 `<= done`，且持有 `pool_lock`。
                unsafe {
                    destroy_retired_resource(&self.inner.device, self.inner.descriptor_pool, res);
                }
            }
        }
    }

    pub(crate) fn submit_cb_returning_fence(
        &self,
        cb: vk::CommandBuffer,
        final_layouts: HashMap<u64, vk::ImageLayout>,
    ) -> Result<u64, GpuError> {
        let queue_guard = self
            .inner
            .queue_submit_lock
            .lock()
            .expect("vulkan queue lock");
        let next_val = {
            let st = self.inner.state.lock().expect("vulkan state lock");
            st.last_signaled_fence
                .checked_add(1)
                .ok_or_else(|| GpuError::FenceFailed {
                    message: String::from("Vulkan timeline semaphore value overflow"),
                })?
        };
        let cb_infos = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
        let sig_infos = [vk::SemaphoreSubmitInfo::default()
            .semaphore(self.inner.timeline_sem)
            .value(next_val)
            .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
        let submit = vk::SubmitInfo2::default()
            .command_buffer_infos(&cb_infos)
            .signal_semaphore_infos(&sig_infos);
        // SAFETY: `queue_submit_lock` 串行化队列提交并保证时间线递增，`synchronization2` 已启用。
        let res = unsafe {
            self.inner
                .device
                .queue_submit2(self.inner.queue, &[submit], vk::Fence::null())
        };
        if let Err(e) = res {
            drop(queue_guard);
            self.free_unused_command_buffer(cb);
            return Err(GpuError::DeviceLost {
                message: format!("vkQueueSubmit2 failed: {e}"),
            });
        }
        {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.last_signaled_fence = next_val;
            st.in_flight_cmd_bufs.push((next_val, cb));
            for (tex_raw, lay) in final_layouts {
                if let Some(img) = st.images.get_mut(&tex_raw) {
                    img.layout = lay;
                }
            }
        }
        Ok(next_val)
    }

    pub(crate) fn write_buffer_inner(
        &self,
        buffer: BufferId,
        offset: u64,
        data: &[u8],
        sync_gpu: bool,
    ) -> Result<(), GpuError> {
        let (memory, buf_size) = {
            let st = self.inner.state.lock().expect("vulkan state lock");
            let e = st
                .buffers
                .get(&buffer.raw())
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("unknown Vulkan buffer {}", buffer.raw()),
                })?;
            (e.memory, e.size)
        };
        let end =
            offset
                .checked_add(data.len() as u64)
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: String::from("Vulkan write_buffer offset overflow"),
                })?;
        if end > buf_size {
            return Err(GpuError::InvalidDescriptor {
                message: format!("Vulkan write_buffer {offset}..{end} exceeds {buf_size}"),
            });
        }
        if data.is_empty() {
            return Ok(());
        }
        if sync_gpu {
            let last = self
                .inner
                .state
                .lock()
                .expect("vulkan state lock")
                .last_signaled_fence;
            if last > 0 {
                // SAFETY: 查询已启用的 Timeline Semaphore 当前完成值。
                let done = unsafe {
                    self.inner
                        .device
                        .get_semaphore_counter_value(self.inner.timeline_sem)
                }
                .unwrap_or(0);
                if done < last && !self.wait_fence(last, 10_000)? {
                    return Err(GpuError::FenceFailed {
                        message: String::from(
                            "Vulkan write_buffer timed out waiting for in-flight GPU work",
                        ),
                    });
                }
            }
        }
        let _map = self.inner.map_lock.lock().expect("vulkan map lock");
        // SAFETY: 所有缓冲均分配自 `HOST_VISIBLE | HOST_COHERENT` 内存且区间在界内，由 `map_lock` 串行化映射。
        unsafe {
            let ptr = self
                .inner
                .device
                .map_memory(
                    memory,
                    offset,
                    data.len() as u64,
                    vk::MemoryMapFlags::empty(),
                )
                .map_err(|e| GpuError::Validation {
                    message: format!("vkMapMemory failed: {e}"),
                })?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
            self.inner.device.unmap_memory(memory);
        }
        Ok(())
    }

    pub(crate) fn get_buffer_details(
        &self,
        id: BufferId,
    ) -> Option<(vk::Buffer, u64, BufferUsages)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.buffers
            .get(&id.raw())
            .map(|b| (b.buffer, b.size, b.usage))
    }

    pub(crate) fn get_image_full_details(
        &self,
        id: TextureId,
    ) -> Option<(vk::Image, VkTexMeta, vk::ImageLayout)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.images
            .get(&id.raw())
            .map(|i| (i.image, i.meta, i.layout))
    }

    pub(crate) fn get_image_view_full_details(
        &self,
        id: TextureViewId,
    ) -> Option<(
        vk::ImageView,
        TextureId,
        vk::Image,
        VkTexMeta,
        vk::ImageLayout,
    )> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let v = st.image_views.get(&id.raw())?;
        let i = st.images.get(&v.texture_id.raw())?;
        Some((v.view, v.texture_id, i.image, i.meta, i.layout))
    }

    pub(crate) fn get_bind_group_entry(&self, id: BindGroupId) -> Option<VkBindGroupEntry> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.bind_groups.get(&id.raw()).cloned()
    }

    pub(crate) fn get_render_pipeline(
        &self,
        id: RenderPipelineId,
    ) -> Option<(vk::Pipeline, vk::PipelineLayout, u32)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.render_pipelines
            .get(&id.raw())
            .map(|p| (p.pipeline, p.layout, p.root_constants_bytes))
    }

    pub(crate) fn get_compute_pipeline(
        &self,
        id: ComputePipelineId,
    ) -> Option<(vk::Pipeline, vk::PipelineLayout, u32)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.compute_pipelines
            .get(&id.raw())
            .map(|p| (p.pipeline, p.layout, p.root_constants_bytes))
    }

    pub(crate) fn pipeline_cache(&self) -> vk::PipelineCache {
        self.inner.pipeline_cache
    }

    pub(crate) fn get_sampler(&self, id: SamplerId) -> Option<vk::Sampler> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.samplers.get(&id.raw()).copied()
    }

    pub(crate) fn get_bind_slot_layout(
        &self,
        id: BindSlotLayoutId,
    ) -> Result<(vk::DescriptorSetLayout, Vec<StaticBindSlotEntry>), GpuError> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let l = st
            .bind_slot_layouts
            .get(&id.raw())
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan layout {}", id.raw()),
            })?;
        Ok((l.layout, l.entries.clone()))
    }

    pub(crate) fn collect_descriptor_set_layouts(
        &self,
        ids: &[BindSlotLayoutId],
    ) -> Result<Vec<vk::DescriptorSetLayout>, GpuError> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let l =
                st.bind_slot_layouts
                    .get(&id.raw())
                    .ok_or_else(|| GpuError::InvalidDescriptor {
                        message: format!("unknown Vulkan bind slot layout {}", id.raw()),
                    })?;
            out.push(l.layout);
        }
        Ok(out)
    }

    pub(crate) fn insert_bind_group(&self, entry: VkBindGroupEntry) -> BindGroupId {
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.bind_groups.insert(id, entry);
        BindGroupId::from_raw(id).expect("non-zero id")
    }

    pub(crate) fn insert_render_pipeline(&self, entry: VkPipelineEntry) -> RenderPipelineId {
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.render_pipelines.insert(id, entry);
        RenderPipelineId::from_raw(id).expect("non-zero id")
    }

    pub(crate) fn insert_compute_pipeline(&self, entry: VkPipelineEntry) -> ComputePipelineId {
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.compute_pipelines.insert(id, entry);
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
        if desc.size == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("Vulkan buffer size must be > 0"),
            });
        }
        let usage = to_vk_buffer_usage(desc.usage)
            | vk::BufferUsageFlags::TRANSFER_SRC
            | vk::BufferUsageFlags::TRANSFER_DST;
        let info = vk::BufferCreateInfo::default()
            .size(desc.size)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        // SAFETY: 逻辑设备有效。
        let buffer = unsafe { self.inner.device.create_buffer(&info, None) }.map_err(|e| {
            GpuError::OutOfMemory {
                message: format!("vkCreateBuffer failed: {e}"),
            }
        })?;
        // SAFETY: 查询刚创建缓冲的内存需求。
        let req = unsafe { self.inner.device.get_buffer_memory_requirements(buffer) };
        let mem_idx = match self.find_memory_type(
            req.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        ) {
            Ok(idx) => idx,
            Err(err) => {
                // SAFETY: 内存类型查找失败销毁缓冲避免泄漏。
                unsafe { self.inner.device.destroy_buffer(buffer, None) };
                return Err(err);
            }
        };
        let alloc_info = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(mem_idx);
        // SAFETY: 内存类型下标满足 `req.memory_type_bits` 且设备有效。
        let memory =
            unsafe { self.inner.device.allocate_memory(&alloc_info, None) }.map_err(|e| {
                // SAFETY: 分配失败销毁缓冲避免泄漏。
                unsafe { self.inner.device.destroy_buffer(buffer, None) };
                GpuError::OutOfMemory {
                    message: format!("vkAllocateMemory(buffer) failed: {e}"),
                }
            })?;
        // SAFETY: `memory` 满足对齐与尺寸需求。
        if let Err(e) = unsafe { self.inner.device.bind_buffer_memory(buffer, memory, 0) } {
            // SAFETY: 绑定失败释放缓冲与显存。
            unsafe {
                self.inner.device.destroy_buffer(buffer, None);
                self.inner.device.free_memory(memory, None);
            }
            return Err(GpuError::Validation {
                message: format!("vkBindBufferMemory failed: {e}"),
            });
        }
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.buffers.insert(
            id,
            VkBufferEntry {
                buffer,
                memory,
                size: desc.size,
                usage: desc.usage,
            },
        );
        Ok(BufferId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_buffer(&self, id: BufferId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.buffers.remove(&id.raw())
        };
        if let Some(entry) = removed {
            self.retire_or_destroy(VkRetiredResource::Buffer(entry.buffer, entry.memory));
        }
    }

    fn write_buffer(&self, buffer: BufferId, offset: u64, data: &[u8]) -> Result<(), GpuError> {
        self.write_buffer_inner(buffer, offset, data, true)
    }

    fn stage_upload_slice(&self, alignment: u64, data: &[u8]) -> Result<UploadRingSlice, GpuError> {
        let size = (data.len() as u64).max(alignment.max(4));
        let id = self.create_buffer(&BufferDescriptor {
            label: Some("zenui vulkan upload slice"),
            size,
            usage: BufferUsages::UNIFORM
                | BufferUsages::VERTEX
                | BufferUsages::INDEX
                | BufferUsages::STORAGE
                | BufferUsages::COPY_SRC,
        })?;
        if !data.is_empty()
            && let Err(err) = self.write_buffer_inner(id, 0, data, false)
        {
            self.destroy_buffer(id);
            return Err(err);
        }
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.upload_ring_buffers.push(id);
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
        for id in ids {
            self.destroy_buffer(id);
        }
    }

    fn create_texture(&self, desc: &TextureDescriptor<'_>) -> Result<TextureId, GpuError> {
        if desc.size.width == 0
            || desc.size.height == 0
            || desc.size.depth_or_array_layers == 0
            || desc.mip_level_count == 0
        {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("Vulkan texture dimensions and mip_level_count must be > 0"),
            });
        }
        let image_type = match desc.dimension {
            TextureDimension::D2 => vk::ImageType::TYPE_2D,
            TextureDimension::D3 => vk::ImageType::TYPE_3D,
        };
        let info = vk::ImageCreateInfo::default()
            .image_type(image_type)
            .format(to_vk_format(desc.format))
            .extent(vk::Extent3D {
                width: desc.size.width,
                height: desc.size.height,
                depth: desc.size.depth_or_array_layers,
            })
            .mip_levels(desc.mip_level_count)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(
                to_vk_image_usage(desc.usage, desc.format)
                    | vk::ImageUsageFlags::TRANSFER_SRC
                    | vk::ImageUsageFlags::TRANSFER_DST,
            )
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        // SAFETY: 逻辑设备有效。
        let image = unsafe { self.inner.device.create_image(&info, None) }.map_err(|e| {
            GpuError::OutOfMemory {
                message: format!("vkCreateImage failed: {e}"),
            }
        })?;
        // SAFETY: 查询图像内存需求。
        let req = unsafe { self.inner.device.get_image_memory_requirements(image) };
        let mem_idx = match self
            .find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .or_else(|_| {
                self.find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::empty())
            }) {
            Ok(idx) => idx,
            Err(err) => {
                // SAFETY: 查找内存类型失败销毁图像避免泄漏。
                unsafe { self.inner.device.destroy_image(image, None) };
                return Err(err);
            }
        };
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(mem_idx);
        // SAFETY: 内存类型满足图像需求。
        let memory = unsafe { self.inner.device.allocate_memory(&alloc, None) }.map_err(|e| {
            // SAFETY: 分配失败销毁图像。
            unsafe { self.inner.device.destroy_image(image, None) };
            GpuError::OutOfMemory {
                message: format!("vkAllocateMemory(image) failed: {e}"),
            }
        })?;
        // SAFETY: 绑定图像与对应显存。
        if let Err(e) = unsafe { self.inner.device.bind_image_memory(image, memory, 0) } {
            // SAFETY: 绑定失败释放图像与显存。
            unsafe {
                self.inner.device.destroy_image(image, None);
                self.inner.device.free_memory(memory, None);
            }
            return Err(GpuError::Validation {
                message: format!("vkBindImageMemory failed: {e}"),
            });
        }
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.images.insert(
            id,
            VkImageEntry {
                image,
                memory,
                meta: VkTexMeta {
                    size: desc.size,
                    format: desc.format,
                    dimension: desc.dimension,
                    usage: desc.usage,
                    mip_levels: desc.mip_level_count,
                },
                layout: vk::ImageLayout::UNDEFINED,
            },
        );
        Ok(TextureId::from_raw(id).expect("non-zero id"))
    }

    fn create_texture_view(
        &self,
        texture: TextureId,
        desc: &TextureViewDescriptor<'_>,
    ) -> Result<TextureViewId, GpuError> {
        let (image, format, default_dim) = {
            let st = self.inner.state.lock().expect("vulkan state lock");
            let img = st
                .images
                .get(&texture.raw())
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("unknown Vulkan texture {}", texture.raw()),
                })?;
            (
                img.image,
                desc.format.unwrap_or(img.meta.format),
                img.meta.dimension,
            )
        };
        let view_dim = desc.dimension.unwrap_or(default_dim);
        if view_dim != default_dim {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Vulkan texture view dimension {view_dim:?} mismatches image dimension {default_dim:?}"
                ),
            });
        }
        let view_type = match view_dim {
            TextureDimension::D2 => vk::ImageViewType::TYPE_2D,
            TextureDimension::D3 => vk::ImageViewType::TYPE_3D,
        };
        let info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(view_type)
            .format(to_vk_format(format))
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: to_vk_image_aspect(format),
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            });
        // SAFETY: 底层图像有效且格式合法。
        let view = unsafe { self.inner.device.create_image_view(&info, None) }.map_err(|e| {
            GpuError::Validation {
                message: format!("vkCreateImageView failed: {e}"),
            }
        })?;
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.image_views.insert(
            id,
            VkImageViewEntry {
                texture_id: texture,
                view,
            },
        );
        Ok(TextureViewId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_texture(&self, id: TextureId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.images.remove(&id.raw())
        };
        if let Some(entry) = removed {
            self.retire_or_destroy(VkRetiredResource::Image(entry.image, entry.memory));
        }
    }

    fn destroy_texture_view(&self, id: TextureViewId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.image_views.remove(&id.raw())
        };
        if let Some(entry) = removed {
            self.retire_or_destroy(VkRetiredResource::ImageView(entry.view));
        }
    }

    fn texture_view_info(&self, view: TextureViewId) -> Option<(TextureFormat, u32, u32)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let v = st.image_views.get(&view.raw())?;
        let img = st.images.get(&v.texture_id.raw())?;
        Some((img.meta.format, img.meta.size.width, img.meta.size.height))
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
            .address_mode_w(to_vk_address_mode(desc.address_mode_w));
        // SAFETY: 逻辑设备有效。
        let sampler = unsafe { self.inner.device.create_sampler(&info, None) }.map_err(|e| {
            GpuError::OutOfMemory {
                message: format!("vkCreateSampler failed: {e}"),
            }
        })?;
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.samplers.insert(id, sampler);
        Ok(SamplerId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_sampler(&self, id: SamplerId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.samplers.remove(&id.raw())
        };
        if let Some(s) = removed {
            self.retire_or_destroy(VkRetiredResource::Sampler(s));
        }
    }

    fn create_bind_slot_layout(
        &self,
        desc: &StaticBindLayoutDescriptor<'_>,
    ) -> Result<BindSlotLayoutId, GpuError> {
        let mut seen = HashSet::with_capacity(desc.entries.len());
        let mut bindings = Vec::with_capacity(desc.entries.len());
        for e in desc.entries {
            if !seen.insert(e.binding) {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("duplicate Vulkan layout binding {}", e.binding),
                });
            }
            bindings.push(
                vk::DescriptorSetLayoutBinding::default()
                    .binding(e.binding)
                    .descriptor_type(to_vk_descriptor_type(e.kind))
                    .descriptor_count(1)
                    .stage_flags(to_vk_shader_stages(e.visibility)),
            );
        }
        let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        // SAFETY: 逻辑设备有效。
        let layout = unsafe { self.inner.device.create_descriptor_set_layout(&info, None) }
            .map_err(|e| GpuError::Validation {
                message: format!("vkCreateDescriptorSetLayout failed: {e}"),
            })?;
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.bind_slot_layouts.insert(
            id,
            VkLayoutEntry {
                layout,
                entries: desc.entries.to_vec(),
            },
        );
        Ok(BindSlotLayoutId::from_raw(id).expect("non-zero id"))
    }

    fn destroy_bind_slot_layout(&self, id: BindSlotLayoutId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.bind_slot_layouts.remove(&id.raw())
        };
        if let Some(entry) = removed {
            self.retire_or_destroy(VkRetiredResource::DescriptorSetLayout(entry.layout));
        }
    }

    fn create_bind_group(&self, desc: &BindGroupDescriptor<'_>) -> Result<BindGroupId, GpuError> {
        self.create_bind_group_impl(desc)
    }

    fn destroy_bind_group(&self, id: BindGroupId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.bind_groups.remove(&id.raw())
        };
        if let Some(entry) = removed {
            self.retire_or_destroy(VkRetiredResource::DescriptorSet(entry.set));
        }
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
        if let Some(p) = removed {
            self.retire_or_destroy(VkRetiredResource::Pipeline(p.pipeline, p.layout));
        }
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
        if let Some(p) = removed {
            self.retire_or_destroy(VkRetiredResource::Pipeline(p.pipeline, p.layout));
        }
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
        let (cb, final_layouts) = command_buffer.take_submission()?;
        let _ = self.submit_cb_returning_fence(cb, final_layouts)?;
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
        if !offset.is_multiple_of(4) || !size.is_multiple_of(4) {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Vulkan readback_buffer offset {offset} and size {size} must be 4-byte aligned"
                ),
            });
        }
        let (memory, buf_size, usage) = {
            let st = self.inner.state.lock().expect("vulkan state lock");
            let e = st
                .buffers
                .get(&buffer.raw())
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("unknown Vulkan buffer {}", buffer.raw()),
                })?;
            (e.memory, e.size, e.usage)
        };
        if !usage.contains(BufferUsages::COPY_SRC)
            || offset.checked_add(size).is_none_or(|end| end > buf_size)
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!("invalid Vulkan readback_buffer slice {offset}..+{size}"),
            });
        }
        let size_usize = usize::try_from(size).map_err(|_| GpuError::InvalidDescriptor {
            message: format!("Vulkan readback_buffer size {size} exceeds usize"),
        })?;
        if size_usize == 0 {
            return Ok(Vec::new());
        }
        if !self.signal_and_wait_fence(10_000)? {
            return Err(GpuError::ReadbackFailed {
                message: String::from("Vulkan readback_buffer fence wait timed out"),
            });
        }
        let mut out = vec![0u8; size_usize];
        let _map = self.inner.map_lock.lock().expect("vulkan map lock");
        // SAFETY: 队列时间线围栏已到达且缓冲位于 `HOST_VISIBLE | HOST_COHERENT` 内存，由 `map_lock` 串行化。
        unsafe {
            let ptr = self
                .inner
                .device
                .map_memory(memory, offset, size, vk::MemoryMapFlags::empty())
                .map_err(|e| GpuError::ReadbackFailed {
                    message: format!("vkMapMemory(readback) failed: {e}"),
                })?;
            std::ptr::copy_nonoverlapping(ptr.cast::<u8>(), out.as_mut_ptr(), size_usize);
            self.inner.device.unmap_memory(memory);
        }
        Ok(out)
    }

    fn signal_and_wait_fence(&self, timeout_ms: u32) -> Result<bool, GpuError> {
        let cb = self.allocate_command_buffer()?;
        // SAFETY: 结束空命令缓冲以便借 `queue_submit2` 触发 Timeline Semaphore 递增信号。
        if let Err(e) = unsafe { self.inner.device.end_command_buffer(cb) } {
            self.free_unused_command_buffer(cb);
            return Err(GpuError::FenceFailed {
                message: format!("vkEndCommandBuffer(fence) failed: {e}"),
            });
        }
        let target = self.submit_cb_returning_fence(cb, HashMap::new())?;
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
        let semaphores = [self.inner.timeline_sem];
        let vals = [target];
        let wait_info = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&vals);
        let timeout_ns = u64::from(timeout_ms).saturating_mul(1_000_000);
        // SAFETY: Timeline Semaphore 有效。
        match unsafe { self.inner.device.wait_semaphores(&wait_info, timeout_ns) } {
            Ok(()) => {
                self.reclaim_completed();
                Ok(true)
            }
            Err(vk::Result::TIMEOUT) => Ok(false),
            Err(e) => Err(GpuError::FenceFailed {
                message: format!("vkWaitSemaphores failed: {e}"),
            }),
        }
    }

    fn adapter_luid(&self) -> Option<u64> {
        self.inner.adapter_luid
    }

    fn live_resource_counts(&self) -> LiveResourceCounts {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let buffers = st
            .buffers
            .len()
            .saturating_sub(st.upload_ring_buffers.len());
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
