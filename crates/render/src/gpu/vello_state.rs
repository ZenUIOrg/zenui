//! 惰性初始化的 `vello_gpu` 过渡后端状态包装（`#![forbid(unsafe_code)]`）。
//!
//! 所有常规桌面 UI 与高级矢量/裁剪/混合/隔离层/模糊阴影主通道帧均由原生 Tier-0 SDF +
//! Tier-1 `SparseStrips` + `IsolationLayerEngine` 完成，完全不触发 [`VelloState::new`]；
//! 仅当页面命中尚未迁移至 Render-Graph v3 单提交图的离屏 `filter`/`backdrop-filter`/`mask`
//! 效果组时按需创建，用于驱动既有离屏子图渲染。

use vello_gpu::{MemorySettings, RenderSettings, SizeU16};
use zenui_gpu::RenderDevice;

use super::RenderTargetConfig;
use super::wgpu_backend::WgpuDevice;

/// 惰性初始化的 `vello_gpu` 离屏滤镜/背景滤镜过渡渲染器与资源池。
pub(super) struct VelloState {
    pub(super) renderer: vello_gpu::Renderer,
    pub(super) resources: vello_gpu::Resources,
}

impl VelloState {
    pub(super) fn new(device: &WgpuDevice, config: RenderTargetConfig) -> Self {
        let settings =
            RenderSettings::default().with_memory_settings(vello_memory_settings(device));
        let (renderer, resources) = vello_gpu::Renderer::new_with(
            device.wgpu_device(),
            device.wgpu_queue(),
            &config.vello(),
            settings,
        );
        Self {
            renderer,
            resources,
        }
    }
}

/// 构造面向桌面 UI 的低显存 `vello_gpu` 内存预算：
/// - 将默认 `4096×4096`（64 MiB）字形图集缩减为 `1024×1024`（4 MiB，最多 4 页按需自动扩容），
///   同步缩小 CPU 侧字形录制场景；
/// - 将中间图层纹理起步下限降至 `256px`（按需扩至设备上限），避免小不透明层默认占满 `512²` 同时保持 4K/5K 宽层兼容。
fn vello_memory_settings(device: &WgpuDevice) -> MemorySettings {
    let max_layer_dim =
        u16::try_from(device.capabilities().max_texture_dimension_2d).unwrap_or(u16::MAX);
    let mut memory = MemorySettings::default();
    memory.layers_config.min_texture_size = SizeU16::new(256);
    memory.layers_config.max_texture_size = SizeU16::new(max_layer_dim);
    memory.glyph_atlas_config.atlas_size = (1024, 1024);
    memory.glyph_atlas_config.max_atlases = 4;
    memory
}
