//! Linux Vulkan 1.3 实例、物理设备筛选、逻辑设备与管线缓存初始化辅助（`#[cfg(target_os = "linux")]`）。

use std::ffi::{CStr, CString};

use ash::vk;
use zenui_gpu::{
    BackendCapabilities, ColorSpaceSupportFlags, DeviceRequest, GpuAdapterInfo, GpuError,
};

use crate::native::VulkanDeviceOptions;
use crate::native_pipeline::load_initial_vk_pipeline_cache;
use crate::native_resources::VkPipelineCachePersist;

pub(crate) struct VulkanInitHandles {
    pub(crate) entry: ash::Entry,
    pub(crate) instance: ash::Instance,
    pub(crate) physical_device: vk::PhysicalDevice,
    pub(crate) device: ash::Device,
    pub(crate) queue: vk::Queue,
    pub(crate) command_pool: vk::CommandPool,
    pub(crate) descriptor_pool: vk::DescriptorPool,
    pub(crate) pipeline_cache: vk::PipelineCache,
    pub(crate) cache_persist: Option<VkPipelineCachePersist>,
    pub(crate) timeline_sem: vk::Semaphore,
    pub(crate) mem_props: vk::PhysicalDeviceMemoryProperties,
    pub(crate) min_ubo_align: u64,
    pub(crate) min_ssbo_align: u64,
    pub(crate) max_buffer_size: u64,
    pub(crate) max_uniform_buffer_range: u64,
    pub(crate) max_storage_buffer_range: u64,
    pub(crate) max_bound_descriptor_sets: usize,
    pub(crate) max_color_attachments: usize,
    pub(crate) max_vertex_input_bindings: usize,
    pub(crate) max_vertex_input_attributes: u32,
    pub(crate) max_vertex_input_stride: u64,
    pub(crate) max_vertex_attr_offset: u64,
    pub(crate) max_compute_workgroup_count: [u32; 3],
    pub(crate) max_viewport_dimensions: [u32; 2],
    pub(crate) max_framebuffer_dimensions: [u32; 2],
    pub(crate) viewport_bounds_range: [f32; 2],
    pub(crate) independent_blend: bool,
    pub(crate) adapter_info: GpuAdapterInfo,
    pub(crate) capabilities: BackendCapabilities,
    pub(crate) adapter_luid: Option<u64>,
}

pub(crate) fn init_vulkan_device_handles(
    request: &DeviceRequest,
    options: &VulkanDeviceOptions,
) -> Result<VulkanInitHandles, GpuError> {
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
        let base_features = feats2.features;
        if vk12.timeline_semaphore == 0 || vk13.dynamic_rendering == 0 || vk13.synchronization2 == 0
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
            chosen = Some((pd, qf_idx, props, base_features));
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
        independent_blend: base_feats.independent_blend,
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

    let is_fallback = props.device_type == vk::PhysicalDeviceType::CPU;
    let (initial_cache, cache_persist) =
        load_initial_vk_pipeline_cache(options, &props, is_fallback);
    let mut pc_info = vk::PipelineCacheCreateInfo::default();
    if !initial_cache.is_empty() {
        pc_info.initial_data_size = initial_cache.len();
        pc_info.p_initial_data = initial_cache.as_ptr().cast();
    }
    // SAFETY: `initial_cache` 在 `create_pipeline_cache` 期间存活，逻辑设备有效。
    let pipeline_cache = unsafe { device.create_pipeline_cache(&pc_info, None) }.map_err(|e| {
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
    let device_type = match props.device_type {
        vk::PhysicalDeviceType::INTEGRATED_GPU => "IntegratedGpu",
        vk::PhysicalDeviceType::DISCRETE_GPU => "DiscreteGpu",
        vk::PhysicalDeviceType::VIRTUAL_GPU => "VirtualGpu",
        vk::PhysicalDeviceType::CPU => "Cpu",
        _ => "Other",
    };
    let min_ubo_align = props.limits.min_uniform_buffer_offset_alignment.max(1);
    let min_ssbo_align = props.limits.min_storage_buffer_offset_alignment.max(1);
    let mut props13 = vk::PhysicalDeviceVulkan13Properties::default();
    let mut props2 = vk::PhysicalDeviceProperties2::default().push_next(&mut props13);
    // SAFETY: 物理设备已通过 Vulkan 1.3 版本检查，查询扩展属性结构体链存活。
    unsafe { instance.get_physical_device_properties2(pd, &mut props2) };
    let max_buffer_size = if props13.max_buffer_size == 0 {
        256 * 1024 * 1024
    } else {
        props13.max_buffer_size
    };
    let max_uniform_buffer_range = u64::from(props.limits.max_uniform_buffer_range);
    let max_storage_buffer_range = u64::from(props.limits.max_storage_buffer_range);
    let max_bound_descriptor_sets = (props.limits.max_bound_descriptor_sets as usize).clamp(1, 8);
    let max_color_attachments = (props.limits.max_color_attachments as usize).clamp(1, 8);
    let max_vertex_input_bindings = (props.limits.max_vertex_input_bindings as usize).clamp(1, 16);
    let max_vertex_input_attributes = props.limits.max_vertex_input_attributes.clamp(1, 32);
    let max_vertex_input_stride = u64::from(props.limits.max_vertex_input_binding_stride);
    let max_vertex_attr_offset = u64::from(props.limits.max_vertex_input_attribute_offset);
    let max_compute_workgroup_count = props.limits.max_compute_work_group_count;
    let max_viewport_dimensions = props.limits.max_viewport_dimensions;
    let max_framebuffer_dimensions = [
        props.limits.max_framebuffer_width.max(1),
        props.limits.max_framebuffer_height.max(1),
    ];
    let viewport_bounds_range = props.limits.viewport_bounds_range;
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
        min_uniform_buffer_offset_alignment: min_ubo_align as u32,
        min_storage_buffer_offset_alignment: min_ssbo_align as u32,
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

    Ok(VulkanInitHandles {
        entry,
        instance,
        physical_device: pd,
        device,
        queue,
        command_pool,
        descriptor_pool,
        pipeline_cache,
        cache_persist,
        timeline_sem,
        mem_props,
        min_ubo_align,
        min_ssbo_align,
        max_buffer_size,
        max_uniform_buffer_range,
        max_storage_buffer_range,
        max_bound_descriptor_sets,
        max_color_attachments,
        max_vertex_input_bindings,
        max_vertex_input_attributes,
        max_vertex_input_stride,
        max_vertex_attr_offset,
        max_compute_workgroup_count,
        max_viewport_dimensions,
        max_framebuffer_dimensions,
        viewport_bounds_range,
        independent_blend: base_feats.independent_blend != 0,
        adapter_info,
        capabilities,
        adapter_luid,
    })
}
