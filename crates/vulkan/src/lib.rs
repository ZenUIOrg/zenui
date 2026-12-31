//! ZenUI 独立原生 Linux Vulkan 1.3 Dynamic Rendering 图形后端（仅依赖 `zenui-gpu` 与 Linux 最小 `ash`）。
//!
//! 本 crate 与 `zenui-dx12`、`zenui-metal` 严格同构，零 UI/runtime/wgpu/naga/vello 耦合：
//! - 消费离线 SPIR-V 1.3 字节码（零运行期编译器）并校验魔数/版本/字对齐与 `VkPipelineCache` 磁盘头；
//! - Vulkan 1.3 `VK_KHR_dynamic_rendering` + `VK_KHR_synchronization2` + Timeline Semaphore 同步原语；
//! - Wayland 协议协商与优雅降级状态机（`wp_linux_drm_syncobj_v1` Explicit Sync、`wp_color_management_v1`、
//!   `zwp_linux_dmabuf_v1` 与 X11/无头回退）；
//! - DMA-BUF 零拷贝外部 `SurfaceLease` 描述符与跨队列时间线围栏契约。

#![deny(missing_docs)]

pub mod dmabuf;
pub mod dynamic_rendering;
pub mod spirv;
pub mod wayland;

#[cfg(target_os = "linux")]
mod native;
#[cfg(target_os = "linux")]
mod native_conv;
#[cfg(target_os = "linux")]
mod native_init;
#[cfg(target_os = "linux")]
mod native_pipeline;
#[cfg(target_os = "linux")]
mod native_recorder;
#[cfg(target_os = "linux")]
mod native_recorder_pass;
#[cfg(target_os = "linux")]
mod native_resources;

#[cfg(test)]
mod tests;

pub use dmabuf::{
    DRM_FORMAT_ABGR2101010, DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_INVALID,
    DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888, DmaBufPlane, DmaBufSurfaceDesc,
    drm_fourcc_to_texture_format,
};
pub use dynamic_rendering::{
    DynamicAttachmentPlan, VulkanAccessMask, VulkanBarrierPlan, VulkanImageLayout, VulkanStageMask,
    plan_aliasing_first_use, plan_dynamic_attachment, plan_state_barrier,
};
pub use spirv::{
    SPIRV_MAGIC, SpirvHeader, VULKAN_CACHE_HEADER_BYTES, VULKAN_CACHE_MAGIC,
    VULKAN_CACHE_SCHEMA_VERSION, VulkanCacheDecodeError, VulkanPipelineCacheHeader,
    compute_vk_cache_key_sha256, decode_spirv_words, decode_vk_cache_file, encode_vk_cache_file,
    persist_vk_cache_atomic, should_use_disk_pipeline_cache, validate_spirv_binding_manifest,
    validate_spirv_bytes,
};
pub use wayland::{
    LinuxDisplayServer, LinuxPresentationPlan, WaylandProtocolCaps, negotiate_linux_presentation,
};

#[cfg(target_os = "linux")]
pub use native::{VulkanBackend, VulkanDevice, VulkanDeviceOptions};
#[cfg(target_os = "linux")]
pub use native_recorder::{VulkanCommandBuffer, VulkanCommandRecorder};
