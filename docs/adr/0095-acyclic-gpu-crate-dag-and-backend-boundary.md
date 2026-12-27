---
status: accepted
date: 2026-12-27
supersedes: [0001, 0003]
---

# 无环对称 GPU Crate DAG、安全后端抽象与 `unsafe` 审计边界

## 背景

[ADR-0001](0001-windows-host-raw-win32.md) 将全部平台 `unsafe` 代码限定在 `zenui-windows`，[ADR-0003](0003-native-renderer-stack.md) 将首个原生渲染器建立在 `wgpu` 与 `vello_gpu` 之上并承诺通过 `scene` seam 保持后端可替换。当前工作区中，`zenui-render` 与 `zenui-windows` 均直接链接 `wgpu`，`zenui-render` 的无头测试套件（`tests/gpu.rs`、`tests/gpu_suites/*`、`tests/renderer_probes.rs`）与 `zenui-gallery` 依赖 `zenui-render` 内部设备创建，而 `zenui-windows` 向下依赖 `zenui-render`。

当运行期逐步用原生 DX12（以及后续 Metal / Vulkan）后端取代 `wgpu` 与运行期着色器编译器 `naga` 时，若将原生 DX12 后端直接放入 `zenui-windows`，`zenui-render` 的无头 GPU 设备与测试路径要么无法脱离 `wgpu`，要么必须反向依赖 `zenui-windows` 形成 crate 环路；同时将 D3D12/DXGI 绑定进开启 30 余项 Win32 UI/UIA/IME/OLE 特性的 `zenui-windows`，也会使纯 GPU 后端与宿主窗口逻辑强耦合且无法与未来的 `zenui-metal` / `zenui-vulkan` 保持对称。

## 决策

部分取代 [ADR-0001](0001-windows-host-raw-win32.md) 中“平台 `unsafe` 仅限于 `zenui-windows`”的条款（保留 `zenui-windows` 使用原始 Win32 及根 `zenui` 保持 `#![forbid(unsafe_code)]` 与无头边界的条款），并部分取代 [ADR-0003](0003-native-renderer-stack.md) 中“渲染器直接绑定 `wgpu`”的条款（保留 Taffy / Parley / glifo / skrifa 栈与 `scene` seam）：

1. **无环对称 GPU Crate DAG**：
   - **`zenui-gpu`（`#![forbid(unsafe_code)]`，零 workspace 依赖）**：平台与后端无关的安全抽象 crate，仅定义 `RenderDevice`（每 `Host` 共享 1 份，持有图集、PSO 缓存与上传环）、`RenderSurface`（每窗口 1 份）与 `CommandRecorder` 三组 trait 及配套值类型，禁止引入任何 Win32 crate、`wgpu`、`naga`、`vello_gpu` 或原始 FFI 调用面。
   - **`zenui-dx12 -> zenui-gpu`（极薄独立 DX12 后端 crate）**：仅依赖 `zenui-gpu` 作为 workspace 依赖；显式在 `[target.'cfg(windows)'.dependencies]` 下独立声明最小 `windows` 特性集（仅限 D3D12/DXGI、DisplayConfig、`Foundation`/`Threading`/`Com`/`Security`/`LibraryLoader`/`Memory` 及合成时钟/DWM 最小原语），严禁复用开启 UIA/IME/OLE/DirectWrite/Shell/Windowing 特性的根 `windows.workspace = true`，严禁引入 `wgpu`、`naga`、`vello_gpu` 或任何上层 UI/runtime/host/render crate。该边界与后续跨平台独立 crate `zenui-metal -> zenui-gpu`、`zenui-vulkan -> zenui-gpu` 完全对称。
   - **`zenui-render` 与 `zenui-windows` 的单向接入**：`zenui-render` 正常依赖 `zenui-gpu`，并在 `[target.'cfg(windows)'.dependencies]` 下条件依赖 `zenui-dx12`（支撑无头 `GpuContext`、`tests/gpu.rs` 与 `zenui-gallery` 零环路建设备与 WARP 读回）；`zenui-windows` 依赖 `zenui-gpu`、`zenui-render` 及 `[target.'cfg(windows)'.dependencies]` 下的 `zenui-dx12`（承接 HWND / DirectComposition 表面接入）。
   - **Facade 与最小无头消费者隔离**：`zenui` facade 与最小无头 SDK consumer 均禁止直接或传递链接 `zenui-gpu` 与 `zenui-dx12`。
2. **`unsafe` 审计边界扩展**：
   - `xtask/src/unsafe_scan.rs` 将平台 `unsafe` 审计白名单由单一 `zenui-windows` 扩展为 `["zenui-windows", "zenui-dx12"]`，对 `zenui-dx12` 执行与 `zenui-windows` 同等级的生产 `SAFETY` 注释与 `unsafe` item 强制审计；`zenui-gpu` 与 `zenui-render` 严格维持 `#![forbid(unsafe_code)]`；`zenui-perf` 的计数 `GlobalAlloc` allowlist 保持不变。
3. **10 项完整 `RenderBackend` 契约冻结面**：
   - `zenui-gpu` 的 `RenderDevice` / `RenderSurface` / `CommandRecorder` 覆盖以下 10 项原语作为过渡 `wgpu` 适配器与原生 `zenui-dx12` / `zenui-metal` / `zenui-vulkan` 后端的统一契约：
     1. 无头设备创建、一等 WARP 适配器、`GpuAdapterInfo`（含 `name`/`backend`/`device_type`/`driver`/`driver_info`/`fallback`）、硬件能力双重门禁（DX12 要求 `ResourceBindingTier >= D3D12_RESOURCE_BINDING_TIER_2` 与 `HighestShaderModel >= D3D_SHADER_MODEL_6_0`，否则跳过或回退 WARP）及 `copy_texture_to_buffer` 围栏同步读回；
     2. 后端无关归一化的 `AcquireStatus::{Ok, Suboptimal, Timeout, Occluded, Outdated, DeviceLost, Validation}` 状态机（承接并映射 [ADR-0017](0017-device-loss-recovery.md) 的 `CurrentSurfaceTexture`，`Success -> Ok`、`Lost -> DeviceLost`）、代际绑定设备丢失信号与全窗口原子重建销毁序；
     3. 完整 `CommandRecorder` 命令集（`begin/end_render_pass` 含 `Load`/`Clear`/`DontCare`、`Store`/`Discard` 与 `TargetOpacityClass`、`begin/end_compute_pass`、`set_pipeline`/`set_bind_slots`/`set_vertex_buffer`/`set_index_buffer`/`set_root_constants`/`set_scissor_rect`/`set_viewport`/`draw`/`draw_indexed`/`draw_instanced`/`dispatch`、`write_buffer`/录制前定容持久映射上传环、`copy_buffer_to_buffer`/`write_texture_region`/`copy_texture_region`/`clear_resource`、显式 `resource_barrier`/`aliasing_barrier`、`PresentParams { dirty_rects, sync_interval }` 与 `signal_and_wait_fence(timeout_ms)`）；
     4. 静态槽位绑定 ABI、预填充 2048 槽非比较采样器堆表（`nagaSamplerHeap[2048]` + 结构化索引 SRV）与帧内零 `BindGroup` 分配；
     5. 完整纹理维度与格式集（`D2`/`D3`，`R8Unorm`/`Rgba8Unorm`/`Bgra8Unorm`/`Bgra8UnormSrgb`/`R16Float`/`Rgba16Float`/`Rgb10a2Unorm`/`Rg16Uint`/`R32Uint`/`Depth16Unorm`/`Depth24Plus`/`Depth32Float`）及能力查询（含 `R16Float` 线性滤波、`dual_source_blending` 与 `CheckColorSpaceSupport`）；
     6. 每表面 `SurfaceConfig` 色彩空间（`LegacySrgb8`/`LinearScRgb`/`LinearEdr`/`PqBt2020`）、`WindowsColorMode::{Sdr, WideColorGamutSdr, Hdr}`、`sdr_white_level_nits`/`edr_headroom`、透明标志与每表面 `SubpixelLayout`（绝不置于全局设备能力），以及显式 `BlendMode::DualSourceLcd`（含 `SrcAlpha = Zero, DstAlpha = One`）；
     7. 瞬态资源池抽象（过渡 `wgpu` 走安全串行池复用；DX12 走严格三类互斥 `D3D12_RESOURCE_HEAP_TIER_1` Placed-Heap 与 `aliasing_barrier`，严禁纳入 `PersistentTarget` 与交换链）；
     8. 只读存储缓冲（三后端均以 `fake_missing_bindings: false` 显式离线 AOT 映射：HLSL `ShaderModel::V6_0` + `restrict_indexing: false` + `ByteAddressBuffer` RAW SRV；MSL `lang_version >= (1, 2)` + `BoundsCheckPolicy::Unchecked` + 完整 `per_entry_point_map[ep].resources` + `EntryPointResources::sizes_buffer` 设备期只读哑缓冲；SPIR-V `BoundsCheckPolicy::Unchecked` + 恒等 `spv::Options.binding_map`，全三后端禁用 `arrayLength()`）与可选 `ComputePipelineId`；
     9. 离线 AOT 着色器包完整性清单（SHA-256 + DXBC 完整结构与零售校验和验证，明令拒收 `BYPASS`/`PREVIEW_BYPASS` 哨兵 + CI 真实 D3D12 PSO 加载校验）与磁盘 PSO 缓存生命周期（按适配器 LUID/PCI ID/驱动版本/着色器清单 SHA-256/根签名哈希/PSO 描述哈希/schema 版本联合键控，失配自动清空重建，WARP 绕过）；
     10. 平台隔离的不透明代际安全外部表面契约 `ExternalTextureHandle` 与 `SurfaceLease`（含 alpha、色彩空间、源裁剪、朝向、跨队列同步与丢失失效语义）。
4. **`pub use wgpu` 的渐进废弃路径**：
   - `crates/render/src/lib.rs` 现行 `pub use wgpu` 随渲染层迁入 `zenui-gpu::RenderBackend` 逐步收敛，在 Windows 默认运行期依赖树移除 `wgpu` / `naga` 前完成调用方迁移与废弃，仅允许离线着色器工具链（`xtask`）在编译期使用 `naga`。
5. **在 `xtask` 中前置强制规则**：
   - 同步在 `xtask/src/edges.rs`、`xtask/src/unsafe_scan.rs`、`xtask/src/consumer.rs` 与 `xtask/src/metadata.rs` 登记上述全部允许边、`cfg(windows)` 约束、`zenui-dx12` 最小 `windows` 特性白名单与 `unsafe` 审计规则，确保两 crate 落地时立即受 `check-architecture` 约束。

## 后果

- **零依赖环与全平台构建安全**：无头 GPU 测试、`zenui-gallery` 与 `zenui-windows` 可同时共享 `zenui-dx12`，且非 Windows 平台因 `cfg(windows)` 限定不受影响。
- **可控的最小 `unsafe` 扩张**：仅增加 1 个极薄、与 UI/runtime 完全隔离的平台 GPU crate 进入审计白名单，所有渲染算法与 Render-Graph 调度继续留在 `#![forbid(unsafe_code)]` 的 `zenui-render` 与 `zenui-gpu`。
- **过渡期抽象成本**：引入 `zenui-gpu` 后先以薄 `wgpu` 适配器承载全部现有测试，在替换底层驱动时不会重复编写业务渲染逻辑。

## 考虑过的选项

- **将原生 DX12 后端直接放入 `zenui-windows`**：会导致 `zenui-render` 的无头 `GpuContext` 与 GPU 回归测试无法脱离 `wgpu`，或迫使 `zenui-render` 反向依赖 `zenui-windows` 造成依赖环，且使 DX12 代码耦合 30 余项 Win32 UI/UIA/IME/OLE 特性。拒绝。
- **允许 `zenui-render` 直接引入 `unsafe` 调用 D3D12**：破坏 [ADR-0001](0001-windows-host-raw-win32.md) 与 [ADR-0003](0003-native-renderer-stack.md) 对渲染内核 `#![forbid(unsafe_code)]` 的安全隔离，放大整个渲染模块的审计面。拒绝。
- **长期停留在 `wgpu` + 运行期 `naga`**：持续承担运行时 WGSL→DXIL 编译、额外抽象层与交换链 `FLIP_DISCARD` 限制，无法达成零运行期编译器与原生局部呈现控制。拒绝。
