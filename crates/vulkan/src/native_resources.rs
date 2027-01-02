//! Linux Vulkan 1.3 引用计数核心句柄与在途资源钉扎封装（`#[cfg(target_os = "linux")]`）。
//!
//! 关键不变量：
//! - `VkDeviceCore` 持有不可变逻辑设备、命令池、描述符池与时间线信号量，位于所有 `Arc<Vk*Obj>` 的底层，
//!   形成严格无环所有权 DAG，确保在最后一个在途命令或主机操作释放前绝不销毁底层 `VkDevice`；
//! - 每个 Vulkan 资源对象在 `Drop` 中自动销毁句柄，彻底消除手工延迟退役表与单线程/并发 UAF；
//! - 严格全局锁序：`queue_submit_lock < state < core.pool_lock < core.map_lock`；严禁在持有 `state` 或
//!   `core.pool_lock` 期间 drop `Arc<VkBindGroupObj>` 或 `VkPinnedResource`。

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use ash::vk;
use zenui_gpu::{
    BufferId, BufferUsages, DynamicUboSpec, PsoCacheKey, StaticBindSlotEntry, TextureFormat,
    TextureId, ValidatedTexMeta,
};

use crate::spirv::persist_vk_cache_atomic;

pub(crate) struct VkPipelineCachePersist {
    pub(crate) path: PathBuf,
    pub(crate) uuid: [u8; 16],
    pub(crate) key: PsoCacheKey,
}

/// 不可变 Vulkan 设备核心（由所有 `Arc<Vk*Obj>` 与 `VulkanDeviceInner` 共享）。
pub(crate) struct VkDeviceCore {
    pub(crate) _entry: ash::Entry,
    pub(crate) instance: ash::Instance,
    pub(crate) device: ash::Device,
    pub(crate) queue: vk::Queue,
    pub(crate) command_pool: vk::CommandPool,
    pub(crate) descriptor_pool: vk::DescriptorPool,
    pub(crate) pipeline_cache: vk::PipelineCache,
    pub(crate) cache_persist: Option<VkPipelineCachePersist>,
    pub(crate) timeline_sem: vk::Semaphore,
    pub(crate) pool_lock: Mutex<()>,
    pub(crate) map_lock: Mutex<()>,
}

impl Drop for VkDeviceCore {
    fn drop(&mut self) {
        // SAFETY: 所有引用 `VkDeviceCore` 的资源对象与设备表均已析构，先等待队列空闲并持久化缓存后逆序销毁核心对象。
        unsafe {
            let _ = self.device.device_wait_idle();
            if let Some(ref persist) = self.cache_persist
                && let Ok(blob) = self.device.get_pipeline_cache_data(self.pipeline_cache)
                && !blob.is_empty()
            {
                let _ = persist_vk_cache_atomic(&persist.path, persist.uuid, &persist.key, &blob);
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

pub(crate) struct VkBufferObj {
    pub(crate) core: Arc<VkDeviceCore>,
    pub(crate) buffer: vk::Buffer,
    pub(crate) memory: vk::DeviceMemory,
    pub(crate) size: u64,
    pub(crate) usage: BufferUsages,
}

impl Drop for VkBufferObj {
    fn drop(&mut self) {
        // SAFETY: 引用计数归零时所有主机映射、绑定组与在途 GPU 提交均已释放该缓冲。
        unsafe {
            self.core.device.destroy_buffer(self.buffer, None);
            self.core.device.free_memory(self.memory, None);
        }
    }
}

pub(crate) struct VkImageObj {
    pub(crate) core: Arc<VkDeviceCore>,
    pub(crate) image: vk::Image,
    pub(crate) memory: vk::DeviceMemory,
    pub(crate) meta: ValidatedTexMeta,
    pub(crate) committed_layout: AtomicI32,
}

impl VkImageObj {
    pub(crate) fn committed_layout(&self) -> vk::ImageLayout {
        vk::ImageLayout::from_raw(self.committed_layout.load(Ordering::Acquire))
    }

    pub(crate) fn store_committed_layout(&self, layout: vk::ImageLayout) {
        self.committed_layout
            .store(layout.as_raw(), Ordering::Release);
    }
}

impl Drop for VkImageObj {
    fn drop(&mut self) {
        // SAFETY: 引用计数归零时所有视图、绑定组与在途 GPU 提交均已释放该图像。
        unsafe {
            self.core.device.destroy_image(self.image, None);
            self.core.device.free_memory(self.memory, None);
        }
    }
}

pub(crate) struct VkImageViewObj {
    pub(crate) core: Arc<VkDeviceCore>,
    pub(crate) texture_id: TextureId,
    pub(crate) image: Arc<VkImageObj>,
    pub(crate) view: vk::ImageView,
    pub(crate) base_mip_level: u32,
    pub(crate) mip_level_count: u32,
}

impl Drop for VkImageViewObj {
    fn drop(&mut self) {
        // SAFETY: 视图在字段 `image` 析构前先销毁，满足 Vulkan 图像视图先于图像释放的顺序要求。
        unsafe {
            self.core.device.destroy_image_view(self.view, None);
        }
    }
}

pub(crate) struct VkSamplerObj {
    pub(crate) core: Arc<VkDeviceCore>,
    pub(crate) sampler: vk::Sampler,
}

impl Drop for VkSamplerObj {
    fn drop(&mut self) {
        // SAFETY: 引用计数归零时所有绑定组与在途提交均不再引用该采样器。
        unsafe {
            self.core.device.destroy_sampler(self.sampler, None);
        }
    }
}

pub(crate) struct VkLayoutObj {
    pub(crate) core: Arc<VkDeviceCore>,
    pub(crate) layout: vk::DescriptorSetLayout,
    pub(crate) entries: Vec<StaticBindSlotEntry>,
    pub(crate) fingerprint: [u8; 32],
}

impl Drop for VkLayoutObj {
    fn drop(&mut self) {
        // SAFETY: 引用计数归零时所有绑定组均已释放对本布局的依赖。
        unsafe {
            self.core
                .device
                .destroy_descriptor_set_layout(self.layout, None);
        }
    }
}

pub(crate) struct VkBindGroupObj {
    pub(crate) core: Arc<VkDeviceCore>,
    pub(crate) set: vk::DescriptorSet,
    pub(crate) layout_fingerprint: [u8; 32],
    pub(crate) _layout: Arc<VkLayoutObj>,
    pub(crate) _pinned_buffers: Vec<Arc<VkBufferObj>>,
    pub(crate) _pinned_views: Vec<Arc<VkImageViewObj>>,
    pub(crate) _pinned_samplers: Vec<Arc<VkSamplerObj>>,
    pub(crate) sampled_textures: Vec<(TextureId, Arc<VkImageObj>)>,
    pub(crate) ro_storage_buffers: Vec<BufferId>,
    pub(crate) rw_storage_buffers: Vec<BufferId>,
    pub(crate) dynamic_ubos: Vec<DynamicUboSpec>,
}

impl Drop for VkBindGroupObj {
    fn drop(&mut self) {
        let _pool = self
            .core
            .pool_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // SAFETY: 持有 `pool_lock` 满足描述符池外部同步，且引用计数归零保证无在途 GPU 提交使用该描述符集；
        // 描述符集释放后 Rust 才依次析构 `_pinned_*` 与 `_layout`。
        unsafe {
            let _ = self
                .core
                .device
                .free_descriptor_sets(self.core.descriptor_pool, &[self.set]);
        }
    }
}

pub(crate) struct VkPipelineObj {
    pub(crate) core: Arc<VkDeviceCore>,
    pub(crate) pipeline: vk::Pipeline,
    pub(crate) layout: vk::PipelineLayout,
    pub(crate) root_constants_bytes: u32,
    pub(crate) group_layout_fingerprints: Vec<[u8; 32]>,
    pub(crate) color_formats: Vec<TextureFormat>,
    pub(crate) depth_format: Option<TextureFormat>,
    pub(crate) vertex_buffer_count: usize,
    pub(crate) uses_dual_source_lcd: bool,
}

impl Drop for VkPipelineObj {
    fn drop(&mut self) {
        // SAFETY: 引用计数归零时所有在途提交均不再使用该管线与管线布局。
        unsafe {
            self.core.device.destroy_pipeline(self.pipeline, None);
            self.core.device.destroy_pipeline_layout(self.layout, None);
        }
    }
}

/// 命令录制器与在途提交钉扎的资源集合（仅用于 RAII 保活直至围栏完成，随提交完成自动释放）。
#[allow(dead_code)]
pub(crate) enum VkPinnedResource {
    Buffer(Arc<VkBufferObj>),
    Image(Arc<VkImageObj>),
    ImageView(Arc<VkImageViewObj>),
    BindGroup(Arc<VkBindGroupObj>),
    Pipeline(Arc<VkPipelineObj>),
}

/// 录制完成待提交的命令缓冲、入口期望布局与末态布局载荷。
pub(crate) struct VkSubmissionPayload {
    pub(crate) cb: vk::CommandBuffer,
    pub(crate) initial_layouts: Vec<(Arc<VkImageObj>, vk::ImageLayout)>,
    pub(crate) final_layouts: Vec<(Arc<VkImageObj>, vk::ImageLayout)>,
    pub(crate) kept_alive: Vec<VkPinnedResource>,
}

/// 已提交队列等待时间线围栏到达的一批命令缓冲（含可选前置修补缓冲）及其钉扎资源。
pub(crate) struct VkInFlightSubmission {
    pub(crate) fence_val: u64,
    pub(crate) cbs: Vec<vk::CommandBuffer>,
    pub(crate) _kept_alive: Vec<VkPinnedResource>,
}
