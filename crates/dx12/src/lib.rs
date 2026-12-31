//! ZenUI 原生 Direct3D 12 图形后端（仅依赖 `zenui-gpu` 与最小 Win32 D3D12/DXGI 子集）。
//!
//! 本 crate 严格隔离于 UI/runtime/UIA/IME/OLE/DirectWrite 宿主逻辑之外，实现
//! `zenui-gpu` 的 `RenderBackend`、`RenderDevice`、`RenderSurface` 与 `CommandRecorder`
//! 完整契约，包含：
//! - 低功耗主显优先与 `ResourceBindingTier >= Tier2` + `HighestShaderModel >= SM 6.0` 双重门禁及一等 WARP 回退；
//! - `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL` 精确 `R_cur` 局部呈现状态机；
//! - 严格三类互斥 `D3D12_RESOURCE_HEAP_TIER_1` Placed-Heap 瞬态资源池与 `aliasing_barrier`；
//! - 预填充 2048 槽全局非比较 `nagaSamplerHeap`、`space8` 采样器索引结构化缓冲与 `ByteAddressBuffer` RAW SRV；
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
pub use device::{Dx12Backend, Dx12Device, Dx12DeviceOptions};
#[cfg(windows)]
pub use pso_cache::Dx12PipelineLibrary;
#[cfg(windows)]
pub use recorder::{Dx12CommandBuffer, Dx12CommandRecorder};
#[cfg(windows)]
pub use surface::{Dx12Surface, Dx12SurfaceFrame, PresentOutcome};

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
