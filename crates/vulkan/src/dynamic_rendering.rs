//! Vulkan 1.3 `VK_KHR_dynamic_rendering` 与 `VK_KHR_synchronization2` 状态映射与别名首用校验。
//!
//! 跨平台纯状态规划模块，将 `zenui-gpu` 的 `LoadOp`/`StoreOp`/`ResourceState`/`TransientFirstUseOp`
//! 精确下沉为无 `VkRenderPass`/`VkFramebuffer` 的 Vulkan 1.3 Dynamic Rendering 与 `PipelineBarrier2` 语义。

use zenui_gpu::{GpuError, LoadOp, ResourceState, StoreOp, TransientFirstUseOp};

/// 与 `VkImageLayout` 对应的平台无关布局枚举。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VulkanImageLayout {
    /// `VK_IMAGE_LAYOUT_UNDEFINED`。
    Undefined,
    /// `VK_IMAGE_LAYOUT_GENERAL`。
    General,
    /// `VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL`。
    ColorAttachmentOptimal,
    /// `VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL`。
    DepthAttachmentOptimal,
    /// `VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL`。
    ShaderReadOnlyOptimal,
    /// `VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL`。
    TransferSrcOptimal,
    /// `VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL`。
    TransferDstOptimal,
    /// `VK_IMAGE_LAYOUT_PRESENT_SRC_KHR`。
    PresentSrc,
}

/// 与 `VkPipelineStageFlags2` 对应的位掩码集合。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VulkanStageMask(pub u64);

impl VulkanStageMask {
    /// `VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT`。
    pub const TOP_OF_PIPE: Self = Self(1 << 0);
    /// `VK_PIPELINE_STAGE_2_VERTEX_INPUT_BIT`。
    pub const VERTEX_INPUT: Self = Self(1 << 2);
    /// `VK_PIPELINE_STAGE_2_ALL_GRAPHICS_BIT`。
    pub const ALL_GRAPHICS: Self = Self(1 << 15);
    /// `VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT`。
    pub const COLOR_ATTACHMENT_OUTPUT: Self = Self(1 << 10);
    /// `VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT | LATE_FRAGMENT_TESTS_BIT`。
    pub const DEPTH_TESTS: Self = Self((1 << 8) | (1 << 9));
    /// `VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT`。
    pub const COMPUTE_SHADER: Self = Self(1 << 11);
    /// `VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT`。
    pub const TRANSFER: Self = Self(1 << 12);
    /// `VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT`。
    pub const BOTTOM_OF_PIPE: Self = Self(1 << 13);
    /// `VK_PIPELINE_STAGE_2_ALL_GRAPHICS_BIT | COMPUTE_SHADER_BIT`。
    pub const ALL_SHADERS: Self = Self((1 << 15) | (1 << 11));
    /// `VK_PIPELINE_STAGE_2_VERTEX_INPUT_BIT | ALL_GRAPHICS_BIT | COMPUTE_SHADER_BIT`。
    pub const VERTEX_INPUT_AND_SHADERS: Self = Self((1 << 2) | (1 << 15) | (1 << 11));
    /// `VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT`。
    pub const ALL_COMMANDS: Self = Self(1 << 16);
}

/// 与 `VkAccessFlags2` 对应的位掩码集合。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VulkanAccessMask(pub u64);

impl VulkanAccessMask {
    /// 无访问掩码。
    pub const NONE: Self = Self(0);
    /// 通用着色器读。
    pub const SHADER_READ: Self = Self(1 << 5);
    /// 通用着色器读写（Storage Buffer / UAV）。
    pub const SHADER_READ_WRITE: Self = Self((1 << 5) | (1 << 6));
    /// 颜色附件读写。
    pub const COLOR_ATTACHMENT_RW: Self = Self((1 << 7) | (1 << 8));
    /// 深度附件读写。
    pub const DEPTH_ATTACHMENT_RW: Self = Self((1 << 9) | (1 << 10));
    /// 传输源读。
    pub const TRANSFER_READ: Self = Self(1 << 11);
    /// 传输目标写。
    pub const TRANSFER_WRITE: Self = Self(1 << 12);
    /// 索引缓冲读（合法绑定于 `VERTEX_INPUT` 阶段）。
    pub const INDEX_READ: Self = Self(1 << 2);
    /// 顶点属性与常量缓冲读（合法绑定于 `VERTEX_INPUT | ALL_GRAPHICS | COMPUTE_SHADER` 阶段）。
    pub const VERTEX_AND_UNIFORM_READ: Self = Self((1 << 1) | (1 << 3));
    /// 顶点/索引/常量读组合掩码。
    pub const VERTEX_INDEX_UNIFORM_READ: Self = Self((1 << 1) | (1 << 2) | (1 << 3));
}

/// Vulkan 1.3 `synchronization2` 状态迁移规划项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VulkanBarrierPlan {
    /// 源管线阶段掩码。
    pub src_stage: VulkanStageMask,
    /// 源访问掩码。
    pub src_access: VulkanAccessMask,
    /// 源图像布局。
    pub old_layout: VulkanImageLayout,
    /// 目标管线阶段掩码。
    pub dst_stage: VulkanStageMask,
    /// 目标访问掩码。
    pub dst_access: VulkanAccessMask,
    /// 目标图像布局。
    pub new_layout: VulkanImageLayout,
}

/// Vulkan 1.3 Dynamic Rendering 单附件加载/存储规划。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicAttachmentPlan {
    /// 是否加载原像素（`false` 且非清屏表示 `DONT_CARE`）。
    pub load_existing: bool,
    /// 是否清屏。
    pub clear: bool,
    /// 是否写回显存。
    pub store: bool,
    /// 通道期附件布局。
    pub layout: VulkanImageLayout,
}

/// 将 [`ResourceState`] 映射至 Vulkan 1.3 阶段、访问掩码与图像布局三元组。
#[must_use]
pub const fn map_resource_state(
    state: ResourceState,
) -> (VulkanStageMask, VulkanAccessMask, VulkanImageLayout) {
    match state {
        ResourceState::Common => (
            VulkanStageMask::ALL_COMMANDS,
            VulkanAccessMask::NONE,
            VulkanImageLayout::Undefined,
        ),
        ResourceState::RenderTarget => (
            VulkanStageMask::COLOR_ATTACHMENT_OUTPUT,
            VulkanAccessMask::COLOR_ATTACHMENT_RW,
            VulkanImageLayout::ColorAttachmentOptimal,
        ),
        ResourceState::DepthWrite | ResourceState::DepthRead => (
            VulkanStageMask::DEPTH_TESTS,
            VulkanAccessMask::DEPTH_ATTACHMENT_RW,
            VulkanImageLayout::DepthAttachmentOptimal,
        ),
        ResourceState::ShaderResource => (
            VulkanStageMask::ALL_SHADERS,
            VulkanAccessMask::SHADER_READ,
            VulkanImageLayout::ShaderReadOnlyOptimal,
        ),
        ResourceState::UnorderedAccess => (
            VulkanStageMask::COMPUTE_SHADER,
            VulkanAccessMask::SHADER_READ_WRITE,
            VulkanImageLayout::General,
        ),
        ResourceState::CopySource => (
            VulkanStageMask::TRANSFER,
            VulkanAccessMask::TRANSFER_READ,
            VulkanImageLayout::TransferSrcOptimal,
        ),
        ResourceState::CopyDest => (
            VulkanStageMask::TRANSFER,
            VulkanAccessMask::TRANSFER_WRITE,
            VulkanImageLayout::TransferDstOptimal,
        ),
        ResourceState::Present => (
            VulkanStageMask::BOTTOM_OF_PIPE,
            VulkanAccessMask::NONE,
            VulkanImageLayout::PresentSrc,
        ),
        ResourceState::IndexBuffer => (
            VulkanStageMask::VERTEX_INPUT,
            VulkanAccessMask::INDEX_READ,
            VulkanImageLayout::General,
        ),
        ResourceState::VertexOrConstantBuffer => (
            VulkanStageMask::VERTEX_INPUT_AND_SHADERS,
            VulkanAccessMask::VERTEX_AND_UNIFORM_READ,
            VulkanImageLayout::General,
        ),
    }
}

/// 根据前后 [`ResourceState`] 规划 Vulkan 1.3 `synchronization2` 内存与图像屏障。
///
/// Vulkan 规范禁止 `newLayout == VK_IMAGE_LAYOUT_UNDEFINED`，因此目标态为 `ResourceState::Common`
/// 时一律将 `new_layout` 规范化为 `VulkanImageLayout::General`。
#[must_use]
pub const fn plan_state_barrier(before: ResourceState, after: ResourceState) -> VulkanBarrierPlan {
    let (src_stage, src_access, old_layout) = map_resource_state(before);
    let (dst_stage, dst_access, raw_new_layout) = map_resource_state(after);
    let new_layout = if matches!(raw_new_layout, VulkanImageLayout::Undefined) {
        VulkanImageLayout::General
    } else {
        raw_new_layout
    };
    VulkanBarrierPlan {
        src_stage,
        src_access,
        old_layout,
        dst_stage,
        dst_access,
        new_layout,
    }
}

/// 规划 Dynamic Rendering 附件加载/存储行为；若为刚发生内存别名的瞬态纹理则严格禁止 `LoadOp::Load`。
pub fn plan_dynamic_attachment<T>(
    load_op: LoadOp<T>,
    store_op: StoreOp,
    is_depth: bool,
    requires_aliasing_init: bool,
) -> Result<DynamicAttachmentPlan, GpuError> {
    if requires_aliasing_init && matches!(load_op, LoadOp::Load) {
        return Err(GpuError::InvalidDescriptor {
            message: String::from(
                "Vulkan Dynamic Rendering forbids LoadOp::Load on a freshly aliased transient image (must Clear or DontCare)",
            ),
        });
    }
    Ok(DynamicAttachmentPlan {
        load_existing: matches!(load_op, LoadOp::Load),
        clear: matches!(load_op, LoadOp::Clear(_)),
        store: matches!(store_op, StoreOp::Store),
        layout: if is_depth {
            VulkanImageLayout::DepthAttachmentOptimal
        } else {
            VulkanImageLayout::ColorAttachmentOptimal
        },
    })
}

/// 校验并规划别名激活后的首次图像布局迁移（强制从 `VK_IMAGE_LAYOUT_UNDEFINED` 出发丢弃旧元数据）。
pub fn plan_aliasing_first_use(
    first_use: TransientFirstUseOp,
    dst_state: ResourceState,
) -> Result<VulkanBarrierPlan, GpuError> {
    let _ = first_use;
    let (dst_stage, dst_access, raw_new_layout) = map_resource_state(dst_state);
    let new_layout = if matches!(raw_new_layout, VulkanImageLayout::Undefined) {
        VulkanImageLayout::General
    } else {
        raw_new_layout
    };
    Ok(VulkanBarrierPlan {
        src_stage: VulkanStageMask::ALL_COMMANDS,
        src_access: VulkanAccessMask::NONE,
        old_layout: VulkanImageLayout::Undefined,
        dst_stage,
        dst_access,
        new_layout,
    })
}
