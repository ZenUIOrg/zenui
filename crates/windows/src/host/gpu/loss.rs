//! 原生 DX12 设备启动引导、PSO 磁盘缓存配置与跨线程设备丢失信号（ADR-0017）。
//!
//! 丢失回调可能在任意 Win32 线程池线程上触发，只允许原子置位并向宿主窗口投递合并后的
//! `DEVICE_LOSS` 消息，绝不直接触碰 `Host`、`Runtime`、表面或场景；代际号确保旧设备的
//! 迟到回调无法污染新设备状态。

use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use zenui_dx12::{Dx12Device, Dx12DeviceOptions};
use zenui_gpu::{DeviceRequest, GpuError, PsoCachePolicy};

use crate::host::{HostError, host_message};

pub use zenui_gpu::GpuAdapterInfo;

/// 当前设备代的丢失状态；代际、丢失位与丢失序号必须一起读写。
pub(in crate::host) struct DeviceLossState {
    generation: u64,
    lost: bool,
    /// 每次新的丢失递增；恢复只在序号未变时清除信号。
    epoch: u64,
}

/// 当前设备代的丢失信号。
///
/// DX12 设备移除监视器回调在任意线程运行，只允许置位并投递一条合并消息；
/// 回调不接触 Host、Runtime、surface 或 scene。代际号让旧设备的迟到回调
/// 无法触发新设备的恢复。
pub(in crate::host) struct DeviceLossSignal {
    state: Mutex<DeviceLossState>,
    pending: AtomicBool,
    /// 当前接收 `DEVICE_LOSS` 的 HWND 值；零表示没有可投递的窗口。
    target: AtomicIsize,
}

impl DeviceLossSignal {
    pub(in crate::host) fn new() -> Self {
        Self {
            state: Mutex::new(DeviceLossState {
                generation: 0,
                lost: false,
                epoch: 0,
            }),
            pending: AtomicBool::new(false),
            target: AtomicIsize::new(0),
        }
    }

    pub(in crate::host) fn lock(&self) -> std::sync::MutexGuard<'_, DeviceLossState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(in crate::host) fn set_generation(&self, generation: u64) {
        self.lock().generation = generation;
        // 上一代的在途消息不再代表新设备；新回调会重新投递。
        self.pending.store(false, Ordering::SeqCst);
    }

    pub(in crate::host) fn raise(&self, generation: u64) {
        let accepted = {
            let mut state = self.lock();
            if state.generation != generation {
                false
            } else {
                state.lost = true;
                state.epoch = state.epoch.wrapping_add(1);
                true
            }
        };
        if accepted {
            self.post(generation);
        }
    }

    pub(in crate::host) fn mark_lost(&self) {
        let mut state = self.lock();
        state.lost = true;
        state.epoch = state.epoch.wrapping_add(1);
    }

    pub(in crate::host) fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// 回调驱动的投递；旧代设备的迟到回调被信号代际淘汰。
    pub(in crate::host) fn post(&self, generation: u64) {
        if self.lock().generation != generation {
            return;
        }
        self.post_from_host(generation);
    }

    /// 宿主驱动的投递；没有存活目标时保留信号，等目标出现。
    ///
    /// 失败的 staging 会先把信号代际推进到未发布的设备，因此这里不按信号
    /// 代际过滤；`generation` 是宿主已发布的代际，派发端用它淘汰重建完成后
    /// 的迟到消息。
    pub(in crate::host) fn post_from_host(&self, generation: u64) {
        if self.pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(target) = self.target() else {
            self.pending.store(false, Ordering::SeqCst);
            return;
        };
        // 安全：PostMessageW 是线程安全的；失败只释放合并标志，信号仍在。
        if unsafe {
            PostMessageW(
                Some(target),
                host_message::DEVICE_LOSS,
                WPARAM(generation as usize),
                LPARAM(0),
            )
        }
        .is_err()
        {
            self.pending.store(false, Ordering::SeqCst);
        }
    }

    pub(in crate::host) fn observed(&self) {
        self.pending.store(false, Ordering::SeqCst);
    }

    /// 只有丢失序号仍等于 `epoch` 时清除；恢复期间的新丢失不会被吞掉。
    pub(in crate::host) fn clear_if(&self, epoch: u64) -> bool {
        let mut state = self.lock();
        if state.epoch != epoch {
            return false;
        }
        state.lost = false;
        self.observed();
        true
    }

    pub(in crate::host) fn is_lost(&self) -> bool {
        self.lock().lost
    }

    pub(in crate::host) fn set_target(&self, hwnd: Option<HWND>) -> bool {
        let previous = self
            .target
            .swap(hwnd.map_or(0, |hwnd| hwnd.0 as isize), Ordering::SeqCst);
        previous != self.target.load(Ordering::SeqCst)
    }

    pub(in crate::host) fn target(&self) -> Option<HWND> {
        let value = self.target.load(Ordering::SeqCst);
        (value != 0).then_some(HWND(value as *mut core::ffi::c_void))
    }
}

/// 为新 device 安装丢失回调，并让信号接受这一代。
///
/// 调用发生在 surface 配置与渲染器创建之前：staging 期间的丢失也必须进入
/// 信号。每次尝试安装自己的代际；staging 失败时丢弃设备的迟到回调不会与
/// 之后发布的设备代际重合。
pub(in crate::host) fn install_loss_callback(
    device: &Dx12Device,
    loss: &Arc<DeviceLossSignal>,
    generation: u64,
) {
    loss.set_generation(generation);
    let loss = Arc::clone(loss);
    device.set_device_lost_callback(move |_message| loss.raise(generation));
}

/// 设备丢失后的宿主阶段；丢失信号跨重建保留，阶段决定是否还欠一次呈现。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::host) enum LossPhase {
    /// 没有未处理的丢失。
    Clear,
    /// 信号已置位，等待下一次重建。
    Pending,
    /// 已重建但还没有成功呈现；此时不重复创建设备。
    AwaitingPresent,
}

/// 三次恢复尝试后设备仍不可用时的终止错误。
#[derive(Clone, Debug)]
pub struct DeviceLostError {
    /// 本轮丢失事件消耗的恢复尝试次数。
    pub attempts: u32,
    /// 最后一次尝试使用的适配器；没有拿到适配器时是当前 device 的适配器。
    pub adapter: GpuAdapterInfo,
    /// 最后一次尝试的错误描述。
    pub message: String,
}

impl fmt::Display for DeviceLostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "device lost after {} attempts on {} ({}): {}",
            self.attempts, self.adapter.name, self.adapter.backend, self.message
        )
    }
}

impl Error for DeviceLostError {}

/// 一次丢失事件允许的恢复尝试次数。
pub(in crate::host) const MAX_RECOVERY_ATTEMPTS: u32 = 3;

/// 构造宿主原生 DX12 设备的按适配器分桶目录 PSO 缓存配置（v2 缓存不再因单着色器变动驱逐整库）。
pub(in crate::host) fn host_dx12_options() -> Dx12DeviceOptions {
    let pso_cache_dir = if cfg!(test) {
        // 测试期使用系统临时目录下的独立分桶目录：不污染生产 `%LOCALAPPDATA%`，
        // 同时让数百个 `Host::open` 用例共享驱动级 `ID3D12PipelineLibrary1` PSO 缓存（WARP 自动绕过磁盘）。
        Some(std::env::temp_dir().join("zenui-test-pso-cache"))
    } else {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|base| {
                let mut path = PathBuf::from(base);
                path.push("ZenUI");
                path.push("pso-cache");
                path
            })
    };
    Dx12DeviceOptions {
        shader_bundle_sha256: [0u8; 32],
        pso_cache_policy: PsoCachePolicy::default(),
        pso_cache_path: None,
        pso_cache_dir,
    }
}

/// 创建原生 DX12 设备（低功耗主显优先 + Tier2/SM6.0 双重硬件门禁 + 自动回退一等 WARP）。
pub(in crate::host) fn request_dx12_device() -> Result<Dx12Device, HostError> {
    let options = host_dx12_options();
    Dx12Device::create(&DeviceRequest::default(), &options).map_err(|error| match error {
        GpuError::NoAdapter => HostError::NoAdapter,
        other => HostError::Device(other.to_string()),
    })
}

/// 在后台 MTA 线程中提前初始化 DX12 设备的 RAII 句柄，使 `Host::open` 期间的 Win32 窗口、
/// 场景缓存、主题与光标加载与 D3D12 驱动/适配器初始化并发重叠；若 `Host::open` 提前返回错误，
/// 析构自动汇合后台线程，杜绝悬垂线程泄漏。
pub(in crate::host) struct Dx12InitHandle {
    handle: Option<std::thread::JoinHandle<Result<Dx12Device, HostError>>>,
}

struct ComMtaGuard {
    initialized: bool,
}

impl ComMtaGuard {
    fn enter() -> Self {
        // SAFETY: 独立后台线程按多线程套间初始化 COM，仅在 `S_OK`/`S_FALSE` 时配对释放。
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            initialized: hr.is_ok(),
        }
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: 仅与上方成功的 `CoInitializeEx` 配对。
            unsafe { CoUninitialize() };
        }
    }
}

/// 在独立 MTA 线程上启动 `request_dx12_device()`；线程创建失败时在 `join()` 阶段无缝回退同步创建。
pub(in crate::host) fn spawn_dx12_device_init() -> Dx12InitHandle {
    let handle = std::thread::Builder::new()
        .name(String::from("zenui-dx12-init"))
        .spawn(|| {
            let _com = ComMtaGuard::enter();
            request_dx12_device()
        })
        .ok();
    Dx12InitHandle { handle }
}

impl Dx12InitHandle {
    pub(in crate::host) fn join(mut self) -> Result<Dx12Device, HostError> {
        match self.handle.take() {
            Some(handle) => handle.join().map_err(|_| {
                HostError::Device(String::from("DX12 initialization worker thread panicked"))
            })?,
            None => request_dx12_device(),
        }
    }
}

impl Drop for Dx12InitHandle {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
