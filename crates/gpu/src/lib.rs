//! 平台与后端无关的安全 GPU 抽象契约（Tier 2，`#![forbid(unsafe_code)]`）。
//!
//! 本 crate 不依赖任何 workspace crate、Win32 crate 或具体图形后端，仅冻结
//! `RenderBackend`、`RenderDevice`、`RenderSurface`、`CommandRecorder` 与配套值类型，
//! 供 `zenui-render`、过渡 `wgpu` 适配器以及独立原生后端（`zenui-dx12` / `zenui-metal` /
//! `zenui-vulkan`）共同遵守。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod adapter;
mod backend;
mod command;
mod external;
mod format;
mod handle;
mod pipeline;
mod shader_bundle;
mod transient;
mod validation;

pub use adapter::{
    AcquireOutcome, AcquireStatus, BackendCapabilities, DEFAULT_MAX_NON_SAMPLER_BINDINGS,
    DEFAULT_SUBALLOCATED_MAX_BYTES, DEFAULT_SUBALLOCATED_MIN_BYTES, DeviceEpoch, DeviceLossEvent,
    DeviceLossReason, DeviceRequest, GpuAdapterInfo, GpuError, HardwareGateDecision,
    PowerPreference, ResourceBindingTier, ShaderModel, evaluate_dx12_hardware_gate,
};
pub use backend::{
    BindGroupDescriptor, BufferDescriptor, LiveResourceCounts, ReadbackPixels, RenderBackend,
    RenderDevice, RenderSurface, TextureDescriptor, TextureViewDescriptor,
};
pub use command::{
    ClearColor, ColorAttachment, CommandRecorder, ComputePassDescriptor, DepthStencilAttachment,
    IndexFormat, LoadOp, PresentParams, RenderPassDescriptor, StoreOp, TextureCopyOrigin,
    TextureDataLayout, UploadRingSlice,
};
pub use external::{
    ExternalAlphaMode, ExternalOrientation, ExternalSyncKind, ExternalTextureDesc, SurfaceLease,
};
pub use format::{
    AddressMode, BlendComponent, BlendFactor, BlendMode, BlendOperation, BlendState, BufferUsages,
    ColorSpace, ColorSpaceSupportFlags, ColorWrites, CompareFunction, DepthStencilState, Extent3d,
    FilterMode, Origin3d, OutputColorTransformMode, RectU32, SamplerDescriptor, SubpixelLayout,
    SurfaceAlphaMode, SurfaceConfig, TargetOpacityClass, TextureDimension, TextureFormat,
    TextureUsages, ViewportRect, WindowColorTrack, WindowsColorMode,
};
pub use handle::{
    BindGroupId, BindSlotLayoutId, BufferId, ComputePipelineId, ExternalTextureHandle,
    RenderPipelineId, SamplerId, TextureId, TextureViewId,
};
pub use pipeline::{
    AotBindingManifest, AotShaderPayload, BindSlotEntry, BindSlotResource, BindingSlotKind,
    ColorTargetState, ComputePipelineDescriptor, HLSL_SAMPLER_INDEX_BUFFER_SPACE,
    HlslAotBindingMap, HlslBindingTarget, HlslSamplerBindingTarget, MslAotEntryPointMap,
    MslBindingTarget, NAGA_SAMPLER_HEAP_CAPACITY, PrimitiveTopology,
    RESERVED_MSL_SIZES_BUFFER_SLOT, RESERVED_MSL_VERTEX_BUFFER_BASE, RenderPipelineDescriptor,
    SAMPLER_HEAP_SLOT_LINEAR_CLAMP, SAMPLER_HEAP_SLOT_NEAREST_CLAMP,
    SAMPLER_HEAP_SLOT_TRILINEAR_CLAMP, SamplerHeapSlot, ShaderArtifactKind, ShaderBackendTarget,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, SpirvAotBindingMap,
    SpirvBindingTarget, StaticBindLayoutDescriptor, StaticBindSlotEntry, VertexAttribute,
    VertexBufferLayout, VertexFormat, VertexStepMode,
};
pub use shader_bundle::{
    DXBC_BYPASS_DIGEST, DXBC_MAGIC, DXBC_PREVIEW_BYPASS_DIGEST, DxbcContainerInfo,
    DxbcValidationError, PsoCacheKey, PsoCachePolicy, ShaderBundleEntry, ShaderBundleManifest,
    compute_dxbc_checksum, compute_sha256, format_sha256_hex, parse_sha256_hex,
    validate_dxbc_container,
};
pub use transient::{
    AliasingBarrier, BarrierResource, ResourceBarrier, ResourceState, TransientFirstUseOp,
    TransientHeapClass, TransientPoolStats, TransientResourceRole,
};
pub use validation::{
    BufferBindingLimits, BufferCopyValidation, DynamicUboSpec, RenderPipelineLimits,
    ValidatedTexMeta, ValidatedTextureTransfer, canonicalize_bind_slot_layout, mip_extent,
    validate_buffer_binding, validate_buffer_descriptor, validate_compute_pipeline_common,
    validate_copy_buffer_to_buffer, validate_copy_texture_region, validate_copy_texture_to_buffer,
    validate_draw_indexed_bounds, validate_draw_ranges, validate_dynamic_offsets,
    validate_index_buffer_binding, validate_readback_buffer, validate_readback_texture,
    validate_render_pipeline_common, validate_root_constants_write, validate_scissor_rect,
    validate_stage_upload_slice, validate_texture_descriptor, validate_texture_view_descriptor,
    validate_vertex_buffer_binding, validate_viewport, validate_write_buffer,
    validate_write_texture_region,
};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;
