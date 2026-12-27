//! 惰性初始化的 `vello_gpu` 后端状态包装（`#![forbid(unsafe_code)]`）。
//!
//! 常规纯 SDF 桌面界面（矩形、圆角、边框、线性渐变、阴影、单色字形、旋转矢量图标、
//! 非嵌套不透明度组与滚动条）完全不触发 [`VelloState::new`]，从而彻底省去 15 条 `vello_gpu`
//! WGSL 着色器编译、4 MiB+ 字形图集与深度/暂存缓冲的冷启动时间与常驻显存/内存开销。
//! 仅当页面真实命中复杂回退特性（图像、COLR/CBDT 彩色字形、CSS `filter`/`backdrop-filter`、
//! `mask`、`clip-path`、`mix-blend-mode` 等）时按需创建。

use vello_gpu::{MemorySettings, RenderSettings, SizeU16};
use zenui_gpu::RenderDevice;

use super::RenderTargetConfig;
use super::wgpu_backend::WgpuDevice;

/// 惰性初始化的 `vello_gpu` 渲染器、资源池与复用场景编码缓冲。
pub(super) struct VelloState {
    pub(super) renderer: vello_gpu::Renderer,
    pub(super) resources: vello_gpu::Resources,
    /// 跨帧复用的主场景编码缓冲，通过 `reset`/`reset_and_resize` 避免每帧重新分配 `StripStorage`。
    pub(super) main_scene: vello_gpu::Scene,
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
        let main_scene = vello_gpu::Scene::new(config.width.max(1), config.height.max(1));
        Self {
            renderer,
            resources,
            main_scene,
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
