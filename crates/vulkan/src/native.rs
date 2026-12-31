//! Linux Vulkan 1.3 Dynamic Rendering、Timeline Semaphore 与离线 SPIR-V 后端实现（`#[cfg(target_os = "linux")]`）。

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ash::vk;
use zenui_gpu::{
    BackendCapabilities, BindGroupDescriptor, BindGroupId, BindSlotLayoutId, BufferDescriptor,
    BufferId, BufferUsages, ColorSpaceSupportFlags, ComputePipelineDescriptor, ComputePipelineId,
    DeviceEpoch, DeviceRequest, Extent3d, ExternalTextureDesc, ExternalTextureHandle,
    GpuAdapterInfo, GpuError, LiveResourceCounts, PsoCachePolicy, ReadbackPixels, RenderBackend,
    RenderDevice, RenderPipelineDescriptor, RenderPipelineId, SamplerDescriptor, SamplerId,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, TextureCopyOrigin, TextureDataLayout,
    TextureDescriptor, TextureDimension, TextureFormat, TextureId, TextureViewDescriptor,
    TextureViewId, TransientPoolStats, TransientResourceRole, UploadRingSlice,
};

use crate::native_conv::{
    to_vk_address_mode, to_vk_buffer_usage, to_vk_descriptor_type, to_vk_filter, to_vk_format,
    to_vk_image_aspect, to_vk_image_usage, to_vk_mipmap_mode, to_vk_shader_stages,
};
use crate::native_recorder::{VulkanCommandBuffer, VulkanCommandRecorder};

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

struct VkBufferEntry {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    size: u64,
    usage: BufferUsages,
}

struct VkImageEntry {
    image: vk::Image,
    memory: vk::DeviceMemory,
    size: Extent3d,
    format: TextureFormat,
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

pub(crate) struct VkPipelineEntry {
    pub(crate) pipeline: vk::Pipeline,
    pub(crate) layout: vk::PipelineLayout,
}

struct VulkanDeviceState {
    buffers: HashMap<u64, VkBufferEntry>,
    images: HashMap<u64, VkImageEntry>,
    image_views: HashMap<u64, VkImageViewEntry>,
    samplers: HashMap<u64, vk::Sampler>,
    bind_slot_layouts: HashMap<u64, VkLayoutEntry>,
    bind_groups: HashMap<u64, vk::DescriptorSet>,
    render_pipelines: HashMap<u64, VkPipelineEntry>,
    compute_pipelines: HashMap<u64, VkPipelineEntry>,
    external_textures: HashMap<u64, (ExternalTextureHandle, ExternalTextureDesc)>,
    upload_ring_buffers: Vec<BufferId>,
    in_flight_cmd_bufs: Vec<(u64, vk::CommandBuffer)>,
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
    timeline_sem: vk::Semaphore,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    adapter_info: GpuAdapterInfo,
    capabilities: BackendCapabilities,
    adapter_luid: Option<u64>,
    next_id: AtomicU64,
    state: Mutex<VulkanDeviceState>,
}

impl Drop for VulkanDeviceInner {
    fn drop(&mut self) {
        // SAFETY: 销毁设备对象前同步等待所有队列命令完成，并按 Vulkan 析构逆序释放资源。
        unsafe {
            let _ = self.device.device_wait_idle();
            if let Ok(mut st) = self.state.lock() {
                for (_, cb) in st.in_flight_cmd_bufs.drain(..) {
                    self.device.free_command_buffers(self.command_pool, &[cb]);
                }
                for (_, p) in st.render_pipelines.drain() {
                    self.device.destroy_pipeline(p.pipeline, None);
                    self.device.destroy_pipeline_layout(p.layout, None);
                }
                for (_, p) in st.compute_pipelines.drain() {
                    self.device.destroy_pipeline(p.pipeline, None);
                    self.device.destroy_pipeline_layout(p.layout, None);
                }
                for (_, s) in st.bind_groups.drain() {
                    let _ = self.device.free_descriptor_sets(self.descriptor_pool, &[s]);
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
    fn new(request: &DeviceRequest, _options: &VulkanDeviceOptions) -> Result<Self, GpuError> {
        // SAFETY: 动态加载本机 `libvulkan.so.1` 加载器。
        let entry = unsafe { ash::Entry::load() }.map_err(|_| GpuError::NoAdapter)?;

        let app_name = CString::new("ZenUI").expect("static cstr");
        let engine_name = CString::new("ZenUI-Vulkan13").expect("static cstr");
        let app_info = vk::ApplicationInfo::default()
            .application_name(&app_name)
            .engine_name(&engine_name)
            .api_version(vk::make_api_version(0, 1, 3, 0));
        let inst_info = vk::InstanceCreateInfo::default().application_info(&app_info);
        // SAFETY: `app_info` 字符串与结构在 `create_instance` 调用期间存活。
        let instance =
            unsafe { entry.create_instance(&inst_info, None) }.map_err(|e| GpuError::NoDevice {
                message: format!("vkCreateInstance failed: {e}"),
            })?;

        // SAFETY: `instance` 有效。
        let phys_devices = unsafe { instance.enumerate_physical_devices() }.map_err(|_| {
            // SAFETY: 错误路径销毁已创建的实例。
            unsafe { instance.destroy_instance(None) };
            GpuError::NoAdapter
        })?;

        let mut chosen = None;
        let mut best_score = -1i32;
        for pd in phys_devices {
            // SAFETY: 物理设备句柄来自当前 `instance`。
            let props = unsafe { instance.get_physical_device_properties(pd) };
            if props.api_version < vk::make_api_version(0, 1, 3, 0) {
                continue;
            }
            let mut vk12 = vk::PhysicalDeviceVulkan12Features::default();
            let mut vk13 = vk::PhysicalDeviceVulkan13Features::default();
            let mut feats2 = vk::PhysicalDeviceFeatures2::default()
                .push_next(&mut vk12)
                .push_next(&mut vk13);
            // SAFETY: `feats2` 链上各子结构均已正确初始化并存活。
            unsafe { instance.get_physical_device_features2(pd, &mut feats2) };
            if vk12.timeline_semaphore == 0
                || vk13.dynamic_rendering == 0
                || vk13.synchronization2 == 0
            {
                continue;
            }
            // SAFETY: 查询物理设备队列族属性。
            let qfs = unsafe { instance.get_physical_device_queue_family_properties(pd) };
            let qf_idx = qfs.iter().enumerate().find_map(|(i, q)| {
                let needed = vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE;
                (q.queue_count > 0 && q.queue_flags.contains(needed)).then_some(i as u32)
            });
            let Some(qf_idx) = qf_idx else {
                continue;
            };
            let is_cpu = props.device_type == vk::PhysicalDeviceType::CPU;
            if request.force_fallback_adapter && !is_cpu {
                continue;
            }
            let score = match props.device_type {
                vk::PhysicalDeviceType::INTEGRATED_GPU => 3,
                vk::PhysicalDeviceType::DISCRETE_GPU => 2,
                vk::PhysicalDeviceType::VIRTUAL_GPU => 1,
                vk::PhysicalDeviceType::CPU => 0,
                _ => 0,
            };
            if score > best_score {
                best_score = score;
                chosen = Some((pd, qf_idx, props, feats2.features));
            }
        }

        let Some((pd, qf_idx, props, base_feats)) = chosen else {
            // SAFETY: 未找到合格 Vulkan 1.3 设备，释放实例后返回 `NoAdapter`。
            unsafe { instance.destroy_instance(None) };
            return Err(GpuError::NoAdapter);
        };

        let priorities = [1.0f32];
        let queue_infos = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(qf_idx)
            .queue_priorities(&priorities)];
        let enabled_base = vk::PhysicalDeviceFeatures {
            dual_src_blend: base_feats.dual_src_blend,
            ..Default::default()
        };
        let mut req_vk12 = vk::PhysicalDeviceVulkan12Features::default().timeline_semaphore(true);
        let mut req_vk13 = vk::PhysicalDeviceVulkan13Features::default()
            .dynamic_rendering(true)
            .synchronization2(true);
        let dev_info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queue_infos)
            .enabled_features(&enabled_base)
            .push_next(&mut req_vk12)
            .push_next(&mut req_vk13);
        // SAFETY: 所启用的 Vulkan 1.2/1.3 特性已通过 `get_physical_device_features2` 验证。
        let device = unsafe { instance.create_device(pd, &dev_info, None) }.map_err(|e| {
            // SAFETY: 设备创建失败释放实例。
            unsafe { instance.destroy_instance(None) };
            GpuError::NoDevice {
                message: format!("vkCreateDevice failed: {e}"),
            }
        })?;

        // SAFETY: 队列族下标 `qf_idx` 与索引 `0` 已在创建逻辑设备时申请。
        let queue = unsafe { device.get_device_queue(qf_idx, 0) };
        // SAFETY: 查询选中物理设备的内存类型表。
        let mem_props = unsafe { instance.get_physical_device_memory_properties(pd) };

        let cp_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(qf_idx)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        // SAFETY: 逻辑设备有效。
        let command_pool = unsafe { device.create_command_pool(&cp_info, None) }.map_err(|e| {
            // SAFETY: 失败清理逻辑设备与实例。
            unsafe {
                device.destroy_device(None);
                instance.destroy_instance(None);
            }
            GpuError::OutOfMemory {
                message: format!("vkCreateCommandPool failed: {e}"),
            }
        })?;

        let pool_sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::UNIFORM_BUFFER,
                descriptor_count: 1024,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC,
                descriptor_count: 1024,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::STORAGE_BUFFER,
                descriptor_count: 1024,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLED_IMAGE,
                descriptor_count: 1024,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLER,
                descriptor_count: 256,
            },
        ];
        let dp_info = vk::DescriptorPoolCreateInfo::default()
            .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET)
            .max_sets(1024)
            .pool_sizes(&pool_sizes);
        // SAFETY: 逻辑设备有效。
        let descriptor_pool =
            unsafe { device.create_descriptor_pool(&dp_info, None) }.map_err(|e| {
                // SAFETY: 失败按逆序释放已创建对象。
                unsafe {
                    device.destroy_command_pool(command_pool, None);
                    device.destroy_device(None);
                    instance.destroy_instance(None);
                }
                GpuError::OutOfMemory {
                    message: format!("vkCreateDescriptorPool failed: {e}"),
                }
            })?;

        let pc_info = vk::PipelineCacheCreateInfo::default();
        // SAFETY: 逻辑设备有效。
        let pipeline_cache =
            unsafe { device.create_pipeline_cache(&pc_info, None) }.map_err(|e| {
                // SAFETY: 失败按逆序释放已创建对象。
                unsafe {
                    device.destroy_descriptor_pool(descriptor_pool, None);
                    device.destroy_command_pool(command_pool, None);
                    device.destroy_device(None);
                    instance.destroy_instance(None);
                }
                GpuError::OutOfMemory {
                    message: format!("vkCreatePipelineCache failed: {e}"),
                }
            })?;

        let mut sem_type = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let sem_info = vk::SemaphoreCreateInfo::default().push_next(&mut sem_type);
        // SAFETY: `timeline_semaphore` 特性已启用。
        let timeline_sem = unsafe { device.create_semaphore(&sem_info, None) }.map_err(|e| {
            // SAFETY: 失败按逆序释放已创建对象。
            unsafe {
                device.destroy_pipeline_cache(pipeline_cache, None);
                device.destroy_descriptor_pool(descriptor_pool, None);
                device.destroy_command_pool(command_pool, None);
                device.destroy_device(None);
                instance.destroy_instance(None);
            }
            GpuError::OutOfMemory {
                message: format!("vkCreateSemaphore(TIMELINE) failed: {e}"),
            }
        })?;

        // SAFETY: `device_name` 是 Vulkan 规范保证 NUL 结尾的定长 C 字符串数组。
        let dev_name = unsafe { CStr::from_ptr(props.device_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let is_fallback = props.device_type == vk::PhysicalDeviceType::CPU;
        let device_type = match props.device_type {
            vk::PhysicalDeviceType::INTEGRATED_GPU => "IntegratedGpu",
            vk::PhysicalDeviceType::DISCRETE_GPU => "DiscreteGpu",
            vk::PhysicalDeviceType::VIRTUAL_GPU => "VirtualGpu",
            vk::PhysicalDeviceType::CPU => "Cpu",
            _ => "Other",
        };
        let adapter_info = GpuAdapterInfo {
            name: dev_name,
            backend: String::from("Vulkan"),
            device_type: String::from(device_type),
            driver: String::from("Vulkan 1.3"),
            driver_info: format!("driverVersion=0x{:x}", props.driver_version),
            fallback: is_fallback,
        };
        let capabilities = BackendCapabilities {
            max_texture_dimension_2d: props.limits.max_image_dimension2_d,
            max_texture_dimension_3d: props.limits.max_image_dimension3_d,
            min_uniform_buffer_offset_alignment: props
                .limits
                .min_uniform_buffer_offset_alignment
                .max(1) as u32,
            min_storage_buffer_offset_alignment: props
                .limits
                .min_storage_buffer_offset_alignment
                .max(1) as u32,
            max_root_constants_bytes: props.limits.max_push_constants_size.min(128),
            r16_float_linear_filtering: true,
            dual_source_blending: base_feats.dual_src_blend != 0,
            compute_shaders: true,
            placed_heap_aliasing: true,
            color_space_support: ColorSpaceSupportFlags::LEGACY_SRGB8
                | ColorSpaceSupportFlags::LINEAR_SC_RGB,
        };
        let adapter_luid = Some(u64::from_le_bytes(
            props.pipeline_cache_uuid[..8].try_into().expect("8 bytes"),
        ));
        let epoch = DeviceEpoch::new(NEXT_VULKAN_EPOCH.fetch_add(1, Ordering::Relaxed))
            .expect("vulkan epoch non-zero");

        Ok(Self {
            inner: Arc::new(VulkanDeviceInner {
                epoch,
                _entry: entry,
                instance,
                device,
                queue,
                command_pool,
                descriptor_pool,
                pipeline_cache,
                timeline_sem,
                mem_props,
                adapter_info,
                capabilities,
                adapter_luid,
                next_id: AtomicU64::new(1),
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
                    transient_stats: TransientPoolStats::default(),
                    last_signaled_fence: 0,
                }),
            }),
        })
    }

    pub(crate) fn raw_device(&self) -> &ash::Device {
        &self.inner.device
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
        // SAFETY: 命令池有效，单缓冲分配由 `in_flight_cmd_bufs` 或错误路径回收。
        let cbs = unsafe { self.inner.device.allocate_command_buffers(&info) }.map_err(|e| {
            GpuError::OutOfMemory {
                message: format!("vkAllocateCommandBuffers failed: {e}"),
            }
        })?;
        let cb = cbs[0];
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: 刚分配的命令缓冲处于初始态。
        unsafe { self.inner.device.begin_command_buffer(cb, &begin) }.map_err(|e| {
            self.free_unused_command_buffer(cb);
            GpuError::Validation {
                message: format!("vkBeginCommandBuffer failed: {e}"),
            }
        })?;
        Ok(cb)
    }

    pub(crate) fn free_unused_command_buffer(&self, cb: vk::CommandBuffer) {
        // SAFETY: 未提交命令缓冲归还至创建它的命令池。
        unsafe {
            self.inner
                .device
                .free_command_buffers(self.inner.command_pool, &[cb]);
        }
    }

    fn reclaim_completed_cmd_bufs(&self) {
        // SAFETY: 查询已启用的 Timeline Semaphore 当前完成值。
        let Ok(done) = (unsafe {
            self.inner
                .device
                .get_semaphore_counter_value(self.inner.timeline_sem)
        }) else {
            return;
        };
        let mut to_free = Vec::new();
        {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            let mut i = 0;
            while i < st.in_flight_cmd_bufs.len() {
                if st.in_flight_cmd_bufs[i].0 <= done {
                    let (_, cb) = st.in_flight_cmd_bufs.swap_remove(i);
                    to_free.push(cb);
                } else {
                    i += 1;
                }
            }
        }
        if !to_free.is_empty() {
            // SAFETY: 这些命令缓冲对应的 Timeline 值均已完成，不再被 GPU 使用。
            unsafe {
                self.inner
                    .device
                    .free_command_buffers(self.inner.command_pool, &to_free);
            }
        }
    }

    pub(crate) fn get_buffer(&self, id: BufferId) -> Option<vk::Buffer> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.buffers.get(&id.raw()).map(|b| b.buffer)
    }

    pub(crate) fn get_image_details(
        &self,
        id: TextureId,
    ) -> Option<(vk::Image, TextureFormat, vk::ImageLayout)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.images
            .get(&id.raw())
            .map(|i| (i.image, i.format, i.layout))
    }

    pub(crate) fn set_image_layout(&self, id: TextureId, layout: vk::ImageLayout) {
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        if let Some(img) = st.images.get_mut(&id.raw()) {
            img.layout = layout;
        }
    }

    pub(crate) fn get_image_view_details(
        &self,
        id: TextureViewId,
    ) -> Option<(
        vk::ImageView,
        vk::Image,
        u32,
        u32,
        TextureFormat,
        vk::ImageLayout,
    )> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let v = st.image_views.get(&id.raw())?;
        let i = st.images.get(&v.texture_id.raw())?;
        Some((
            v.view,
            i.image,
            i.size.width,
            i.size.height,
            i.format,
            i.layout,
        ))
    }

    pub(crate) fn set_image_layout_for_view(&self, id: TextureViewId, layout: vk::ImageLayout) {
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        if let Some(tex_id) = st.image_views.get(&id.raw()).map(|v| v.texture_id)
            && let Some(img) = st.images.get_mut(&tex_id.raw())
        {
            img.layout = layout;
        }
    }

    pub(crate) fn get_descriptor_set(&self, id: BindGroupId) -> Option<vk::DescriptorSet> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.bind_groups.get(&id.raw()).copied()
    }

    pub(crate) fn get_render_pipeline(
        &self,
        id: RenderPipelineId,
    ) -> Option<(vk::Pipeline, vk::PipelineLayout)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.render_pipelines
            .get(&id.raw())
            .map(|p| (p.pipeline, p.layout))
    }

    pub(crate) fn get_compute_pipeline(
        &self,
        id: ComputePipelineId,
    ) -> Option<(vk::Pipeline, vk::PipelineLayout)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        st.compute_pipelines
            .get(&id.raw())
            .map(|p| (p.pipeline, p.layout))
    }

    pub(crate) fn descriptor_pool(&self) -> vk::DescriptorPool {
        self.inner.descriptor_pool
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

    pub(crate) fn insert_bind_group(&self, set: vk::DescriptorSet) -> BindGroupId {
        let id = self.alloc_raw_id();
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.bind_groups.insert(id, set);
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
        let mem_idx = self.find_memory_type(
            req.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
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
            // SAFETY: 调用方遵守资源生命周期并在使用后销毁。
            unsafe {
                self.inner.device.destroy_buffer(entry.buffer, None);
                self.inner.device.free_memory(entry.memory, None);
            }
        }
    }

    fn write_buffer(&self, buffer: BufferId, offset: u64, data: &[u8]) -> Result<(), GpuError> {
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
        // SAFETY: 所有缓冲均分配自 `HOST_VISIBLE | HOST_COHERENT` 内存且区间在界内。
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
        if !data.is_empty() {
            self.write_buffer(id, 0, data)?;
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
        if desc.size.width == 0 || desc.size.height == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("Vulkan texture dimensions must be > 0"),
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
                depth: desc.size.depth_or_array_layers.max(1),
            })
            .mip_levels(desc.mip_level_count.max(1))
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
        let mem_idx = self
            .find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .or_else(|_| {
                self.find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::empty())
            })?;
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
                size: desc.size,
                format: desc.format,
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
        let (image, format) = {
            let st = self.inner.state.lock().expect("vulkan state lock");
            let img = st
                .images
                .get(&texture.raw())
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("unknown Vulkan texture {}", texture.raw()),
                })?;
            (img.image, desc.format.unwrap_or(img.format))
        };
        let view_type = match desc.dimension.unwrap_or(TextureDimension::D2) {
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
            // SAFETY: 销毁不再使用的图像及对应内存。
            unsafe {
                self.inner.device.destroy_image(entry.image, None);
                self.inner.device.free_memory(entry.memory, None);
            }
        }
    }

    fn destroy_texture_view(&self, id: TextureViewId) {
        let removed = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.image_views.remove(&id.raw())
        };
        if let Some(entry) = removed {
            // SAFETY: 销毁图像视图。
            unsafe {
                self.inner.device.destroy_image_view(entry.view, None);
            }
        }
    }

    fn texture_view_info(&self, view: TextureViewId) -> Option<(TextureFormat, u32, u32)> {
        let st = self.inner.state.lock().expect("vulkan state lock");
        let v = st.image_views.get(&view.raw())?;
        let img = st.images.get(&v.texture_id.raw())?;
        Some((img.format, img.size.width, img.size.height))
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
            // SAFETY: 销毁不再使用的采样器。
            unsafe { self.inner.device.destroy_sampler(s, None) };
        }
    }

    fn create_bind_slot_layout(
        &self,
        desc: &StaticBindLayoutDescriptor<'_>,
    ) -> Result<BindSlotLayoutId, GpuError> {
        let bindings: Vec<vk::DescriptorSetLayoutBinding<'_>> = desc
            .entries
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
            // SAFETY: 销毁描述符集布局。
            unsafe {
                self.inner
                    .device
                    .destroy_descriptor_set_layout(entry.layout, None)
            };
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
        if let Some(set) = removed {
            // SAFETY: 描述符池以 `FREE_DESCRIPTOR_SET` 创建，可释放单个描述符集。
            unsafe {
                let _ = self
                    .inner
                    .device
                    .free_descriptor_sets(self.inner.descriptor_pool, &[set]);
            }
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
            // SAFETY: 销毁图形管线及布局。
            unsafe {
                self.inner.device.destroy_pipeline(p.pipeline, None);
                self.inner.device.destroy_pipeline_layout(p.layout, None);
            }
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
            // SAFETY: 销毁计算管线及布局。
            unsafe {
                self.inner.device.destroy_pipeline(p.pipeline, None);
                self.inner.device.destroy_pipeline_layout(p.layout, None);
            }
        }
    }

    fn acquire_transient_texture(
        &self,
        _role: TransientResourceRole,
        desc: &TextureDescriptor<'_>,
    ) -> Result<(TextureId, TextureViewId), GpuError> {
        let tex = self.create_texture(desc)?;
        let view = self.create_texture_view(tex, &TextureViewDescriptor::default())?;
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
        self.reclaim_completed_cmd_bufs();
        VulkanCommandRecorder::new(self.clone(), self.allocate_command_buffer())
    }

    fn finish_recorder(&self, recorder: Self::Recorder) -> Self::CommandBuffer {
        recorder.finish()
    }

    fn submit(&self, command_buffer: Self::CommandBuffer) -> Result<(), GpuError> {
        let cb = command_buffer.cmd_buf?;
        let next_val = {
            let mut st = self.inner.state.lock().expect("vulkan state lock");
            st.last_signaled_fence = st.last_signaled_fence.wrapping_add(1);
            st.last_signaled_fence
        };
        let cb_infos = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
        let sig_infos = [vk::SemaphoreSubmitInfo::default()
            .semaphore(self.inner.timeline_sem)
            .value(next_val)
            .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
        let submit = vk::SubmitInfo2::default()
            .command_buffer_infos(&cb_infos)
            .signal_semaphore_infos(&sig_infos);
        // SAFETY: `synchronization2` 与 `timeline_semaphore` 均已启用，命令缓冲已完成录制。
        if let Err(e) = unsafe {
            self.inner
                .device
                .queue_submit2(self.inner.queue, &[submit], vk::Fence::null())
        } {
            self.free_unused_command_buffer(cb);
            return Err(GpuError::DeviceLost {
                message: format!("vkQueueSubmit2 failed: {e}"),
            });
        }
        let mut st = self.inner.state.lock().expect("vulkan state lock");
        st.in_flight_cmd_bufs.push((next_val, cb));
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
        if size == 0 {
            return Ok(Vec::new());
        }
        let _ = self.signal_and_wait_fence(10_000)?;
        let mut out = vec![0u8; size as usize];
        // SAFETY: 队列时间线围栏已到达且缓冲位于 `HOST_VISIBLE | HOST_COHERENT` 内存。
        unsafe {
            let ptr = self
                .inner
                .device
                .map_memory(memory, offset, size, vk::MemoryMapFlags::empty())
                .map_err(|e| GpuError::ReadbackFailed {
                    message: format!("vkMapMemory(readback) failed: {e}"),
                })?;
            std::ptr::copy_nonoverlapping(ptr.cast::<u8>(), out.as_mut_ptr(), size as usize);
            self.inner.device.unmap_memory(memory);
        }
        Ok(out)
    }

    fn signal_and_wait_fence(&self, timeout_ms: u32) -> Result<bool, GpuError> {
        let cb = self.allocate_command_buffer()?;
        // SAFETY: 结束空命令缓冲以便借 `queue_submit2` 触发 Timeline Semaphore 递增信号。
        unsafe { self.inner.device.end_command_buffer(cb) }.map_err(|e| GpuError::FenceFailed {
            message: format!("vkEndCommandBuffer(fence) failed: {e}"),
        })?;
        self.submit(VulkanCommandBuffer { cmd_buf: Ok(cb) })?;
        let target = self
            .inner
            .state
            .lock()
            .expect("vulkan state lock")
            .last_signaled_fence;
        let done = self.wait_fence(target, timeout_ms)?;
        if done {
            self.reclaim_completed_cmd_bufs();
        }
        Ok(done)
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
                self.reclaim_completed_cmd_bufs();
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
