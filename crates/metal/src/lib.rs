//! ZenUI 独立原生 Apple Metal 3/4 图形后端（仅依赖 `zenui-gpu` 与 macOS 最小 `objc2-metal` 子集）。
//!
//! 本 crate 与 `zenui-dx12`、`zenui-vulkan` 严格同构，零 UI/runtime/wgpu/naga/vello 耦合：
//! - 离线 `.msl` / `.metallib` 着色器消费与 `buffer(30)` `_mslBufferSizes` 设备期零值哑缓冲保留槽；
//! - `MTLBinaryArchive` 磁盘 PSO 缓存头与 SHA-256 完整性校验、原子落盘及回退适配器绕过；
//! - CoreAnimation `CAMetalLayer` `kCGColorSpaceExtendedLinearSRGB` EDR（`1.0 -> 1.0` SDR 白点恒等、
//!   `maximumExtendedDynamicRangeColorComponentValue` 仅作高光上限）、跨屏通知状态机与 ProMotion 节拍；
//! - macOS 平台原生实现 `zenui-gpu` 完整 `RenderBackend` / `RenderDevice` / `RenderSurface` / `CommandRecorder` 契约。

#![deny(missing_docs)]

pub mod abi;
pub mod archive;
pub mod color;
pub mod present_state;

#[cfg(target_os = "macos")]
mod native;
#[cfg(target_os = "macos")]
mod native_conv;
#[cfg(target_os = "macos")]
mod native_recorder;
#[cfg(target_os = "macos")]
mod native_surface;

#[cfg(test)]
mod tests;

pub use abi::{
    DUMMY_SIZES_BUFFER_MIN_BYTES, MAX_MSL_RESOURCE_BUFFER_SLOTS, MAX_MSL_VERTEX_BUFFER_SLOTS,
    METALLIB_MAGIC, MetalSlotPlan, build_metal_slot_plan, map_vertex_buffer_slot,
    validate_metallib_container, validate_msl_binding_manifest, validate_msl_source,
};
pub use archive::{
    METAL_ARCHIVE_HEADER_BYTES, METAL_ARCHIVE_MAGIC, METAL_ARCHIVE_SCHEMA_VERSION,
    MetalArchiveDecodeError, MetalArchiveHeader, compute_archive_key_sha256, decode_archive_file,
    encode_archive_file, persist_archive_atomic, should_use_disk_archive,
};
pub use color::{
    CG_COLOR_SPACE_EXTENDED_LINEAR_SRGB, CG_COLOR_SPACE_SRGB, MetalLayerColorConfig,
    ProMotionCadence, ScreenChangeTracker, ScreenNotificationKind,
    resolve_metal_layer_color_config,
};
pub use present_state::{MetalPresentPlan, MetalSurfacePresentTracker};

#[cfg(target_os = "macos")]
pub use native::{MetalBackend, MetalDevice, MetalDeviceOptions};
#[cfg(target_os = "macos")]
pub use native_recorder::{MetalCommandBuffer, MetalCommandRecorder};
#[cfg(target_os = "macos")]
pub use native_surface::{MetalFrameHandle, MetalSurface};
