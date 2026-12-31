//! ZenUI 原生 Direct3D 12 图形后端（仅依赖 `zenui-gpu` 与最小 Win32 D3D12/DXGI 子集）。
//!
//! 本 crate 严格隔离于 UI/runtime/UIA/IME/OLE/DirectWrite 宿主逻辑之外，实现
//! `zenui-gpu` 的 `RenderBackend`、`RenderDevice`、`RenderSurface` 与 `CommandRecorder`
//! 完整契约，包含：
//! - 低功耗主显优先与 `ResourceBindingTier >= Tier2` + `HighestShaderModel >= SM 6.0` 双重门禁及一等 WARP 回退；
//! - `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL` 精确 `R_cur` 局部呈现状态机；
//! - 严格三类互斥 `D3D12_RESOURCE_HEAP_TIER_1` Placed-Heap 瞬态资源池与 `aliasing_barrier`；
//! - 规范槽 `0..2` 预初始化、动态槽 `2..2048` 懒初始化的全局非比较 `nagaSamplerHeap`、`space8` 采样器索引结构化缓冲与 `ByteAddressBuffer` RAW SRV；
//! - 零售 DXBC 校验和门禁（明令拒收 `BYPASS`/`PREVIEW_BYPASS`）与 `ID3D12PipelineLibrary1` 磁盘 PSO 缓存；
//! - 经 `LoadLibraryExW("dcomp.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)` 运行期动态解析的 Win11 合成器时钟与 Win10 后台 `DwmFlush` 回退。

#![deny(missing_docs)]

pub mod present_state;
pub mod pso_cache;

#[cfg(windows)]
mod adapter;
#[cfg(windows)]
mod clock;
#[cfg(windows)]
mod conv;
#[cfg(windows)]
mod device;
#[cfg(windows)]
mod device_loss;
#[cfg(windows)]
mod device_pipeline;
#[cfg(windows)]
mod device_readback;
#[cfg(windows)]
mod device_transfer;
#[cfg(windows)]
mod heaps;
#[cfg(windows)]
mod recorder;
#[cfg(windows)]
mod recorder_flush;
#[cfg(windows)]
mod recorder_transfer;
#[cfg(windows)]
mod root_sig;
#[cfg(windows)]
mod surface;

#[cfg(all(test, windows))]
mod tests;
#[cfg(all(test, windows))]
mod tests_pso_parallel;
#[cfg(all(test, windows))]
mod tests_regression;
#[cfg(all(test, windows))]
mod tests_uav_readback;

pub use present_state::{
    DEFAULT_MAX_DIRTY_AREA_DEN, DEFAULT_MAX_DIRTY_AREA_NUM, DEFAULT_MAX_DIRTY_RECTS,
    FlipSequentialDamageTracker, FlipSequentialPolicy, PresentPlan,
};
pub use pso_cache::{
    PSO_CACHE_MAGIC, PSO_CACHE_SCHEMA_VERSION, PsoCacheDecodeError, PsoCacheFileHeader,
    decode_pso_cache_file, encode_pso_cache_file, persist_pso_cache_atomic,
};

#[cfg(windows)]
pub use adapter::{
    DisplayColorInfo, Dx12AdapterHardwareIds, probe_display_color_info_for_origin,
    probe_primary_display_color_info,
};
#[cfg(windows)]
pub use clock::{ClockWaitOutcome, CompositorClock, CompositorClockMode};
#[cfg(windows)]
pub use device::Dx12Device;
#[cfg(windows)]
pub use pso_cache::Dx12PipelineLibrary;
#[cfg(windows)]
pub use recorder::{Dx12CommandBuffer, Dx12CommandRecorder};
#[cfg(windows)]
pub use surface::{Dx12Surface, Dx12SurfaceFrame, PresentOutcome};

/// 创建 [`Dx12Device`] 时的可选磁盘 PSO 缓存配置。
#[cfg(windows)]
#[derive(Clone, Debug, Default)]
pub struct Dx12DeviceOptions {
    /// 保留兼容性字段；DX12 v2 缓存通过逐阶段 DXIL 摘要区分条目，不再将整包摘要写入文件头。
    pub shader_bundle_sha256: [u8; 32],
    /// 磁盘 PSO 缓存生命周期策略（默认对 WARP 绕过、原子写入、失配自动重建）。
    pub pso_cache_policy: zenui_gpu::PsoCachePolicy,
    /// 可选磁盘 PSO 缓存精确文件路径（优先级高于 `pso_cache_dir`）；两者均为 `None` 时不读写磁盘。
    pub pso_cache_path: Option<std::path::PathBuf>,
    /// 可选磁盘 PSO 缓存目录：在适配器选定后按 `dx12-{adapter_luid:016x}-v{schema}.bin` 自动分桶。
    pub pso_cache_dir: Option<std::path::PathBuf>,
}

/// 原生 Direct3D 12 图形后端入口（实现 [`zenui_gpu::RenderBackend`]）。
#[cfg(windows)]
#[derive(Clone, Debug, Default)]
pub struct Dx12Backend {
    options: Dx12DeviceOptions,
}

#[cfg(windows)]
impl Dx12Backend {
    /// 使用默认选项创建 DX12 后端入口。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 携带磁盘 PSO 缓存选项创建 DX12 后端入口。
    #[must_use]
    pub fn with_options(options: Dx12DeviceOptions) -> Self {
        Self { options }
    }
}

#[cfg(windows)]
impl zenui_gpu::RenderBackend for Dx12Backend {
    type Device = Dx12Device;

    fn name(&self) -> &'static str {
        "dx12"
    }

    fn create_headless_device(
        &self,
        request: &zenui_gpu::DeviceRequest,
    ) -> Result<Self::Device, zenui_gpu::GpuError> {
        Dx12Device::create(request, &self.options)
    }
}

/// 环境变量 `ZENUI_STARTUP_TRACE` 设置时返回 `true`（未设置时仅一次原子读，零开销）。
#[cfg(windows)]
#[inline]
pub(crate) fn startup_trace_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("ZENUI_STARTUP_TRACE").is_some())
}

#[cfg(windows)]
#[cold]
#[inline(never)]
pub(crate) fn emit_startup_trace_span(stage: &str, elapsed: std::time::Duration) {
    eprintln!(
        "[zenui-dx12] {stage}: {:.2}ms",
        elapsed.as_secs_f64() * 1000.0
    );
}

#[cfg(windows)]
#[inline]
pub(crate) fn finish_startup_span(stage: &str, started: Option<std::time::Instant>) {
    if let Some(t) = started {
        emit_startup_trace_span(stage, t.elapsed());
    }
}
