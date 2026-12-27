---
status: accepted
date: 2026-12-27
supersedes: [0017, 0094]
---

# DXGI `FLIP_SEQUENTIAL` 零越界局部呈现状态机与低延迟帧调度

## 背景

[ADR-0017](0017-device-loss-recovery.md) 确立了信号分类、代际守卫、3 次有界重试与全窗口原子重建的设备丢失恢复策略，但其适配器选择条款写明“优先高性能硬件适配器”；现行 Windows 宿主（`crates/windows/src/host/gpu/mod.rs`）已因桌面 UI 避免唤醒休眠独显与跨卡拷贝改用 `PowerPreference::LowPower`（DWM 同卡低功耗主显优先），文档与实现需要重新对齐，并在迁移至原生 DX12 后补齐硬件特性阶位门禁。

[ADR-0094](0094-incremental-viewport-resize-and-native-dcomp-sync.md) 确立了视口增量级联布局、512px 拖拽分桶交换链与原生标题栏两阶段 DirectComposition 同步缩放，但受限于 `wgpu` 固定使用 `DXGI_SWAP_EFFECT_FLIP_DISCARD` 与 `PresentMode::Mailbox`，每次呈现必须整帧传输 `PersistentTarget` 至交换链（4K `Bgra8Unorm` 单帧双向带宽达 `66.36 MB`），无法通过 `IDXGISwapChain1::Present1(pDirtyRects)` 实现局部呈现，也未约束 Win11 合成器时钟动态加载与 Win10 非阻塞回退契约。

## 决策

部分取代 [ADR-0017](0017-device-loss-recovery.md) 中关于适配器首选策略的条款（保留其全部设备丢失分类、代际守卫、3 次有界重试、全窗口原子重建、proving pass、`GpuAdapterInfo` 与 `HostError::DeviceLost` 契约），并部分取代 [ADR-0094](0094-incremental-viewport-resize-and-native-dcomp-sync.md) 中关于主交换链使用 `wgpu` `PresentMode::Mailbox`（`FLIP_DISCARD`）与帧节拍实现的条款（保留其视口增量级联/局部布局、Tier 1C 叶变换、512px 拖拽分桶、原生标题栏 `WM_NCCALCSIZE` / `WM_WINDOWPOSCHANGED` 两阶段锁步同步、2 ms 有界围栏与 `resize_60f` 门禁）：

1. **适配器选择与双重硬件门禁（对齐 [ADR-0017](0017-device-loss-recovery.md) 与 [ADR-0095](0095-acyclic-gpu-crate-dag-and-backend-boundary.md)）**：
   - 初次建设备与设备丢失恢复统一采用低功耗主显优先（`PowerPreference::LowPower` / `DXGI_GPU_PREFERENCE_MINIMUM_POWER`），避免唤醒休眠独显与 DWM 跨卡搬运。
   - 原生 `zenui-dx12` 枚举硬件适配器时强制双重校验：`D3D12_FEATURE_DATA_D3D12_OPTIONS::ResourceBindingTier >= D3D12_RESOURCE_BINDING_TIER_2` 与 `D3D12_FEATURE_DATA_SHADER_MODEL`（以 `D3D_SHADER_MODEL_6_0` 探测且 `HighestShaderModel >= D3D_SHADER_MODEL_6_0`）。不满足条件的遗留硬件自动跳过并回退下一合格适配器或一等 WARP（Tier 3 + SM 6.x），且 WARP 回退继续经 `Host::adapter_info()` 的 `fallback` 标志显式可观测。
2. **`DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL` 零越界局部呈现状态机（原生 `zenui-dx12` 专属）**：
   - 使用 `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL`（缓冲数 `B = BufferCount`），维护按成功 `Present1` 序列号驱动的状态表：
     - `present_seq: u64`（仅在 `Present1` 返回 `OK` 时递增，不与渲染帧计数混淆）；
     - `buffer_last_present_seq: [Option<u64>; B]` 与定长 `B - 1` 环 `committed_damage_ring`（严格只记录每次成功 `Present1` 提交的 `PersistentTarget` 实际增量 `effective_damage_s`，严禁将合并后的 `R_cur` 写回环中）；
     - `uncommitted_dirty: DamageRegion`（遇 `Occluded`/超时/跳过呈现时并入累计，绝不丢弃脏区）。
   - **统一共享重置条件**：于交换链创建、`ResizeBuffers`、格式/色彩空间/`WindowsColorMode`/`sdr_white_level_nits`/色调映射上限/`edr_headroom` 切换、设备丢失重建、退出 512px 缩放桶、合成器丢弃，以及每次 `SyncInterval == 0` 呈现后，统一重置 `buffer_last_present_seq = [None; B]` 且 `committed_damage_ring.clear()`，确保离开 `SyncInterval == 0` 突发后必然在 `SyncInterval >= 1` 下重新完成全部 `B` 张缓冲的全帧基线预热。
   - **双态精确转移规则**（设本帧有效增量 `effective_damage = uncommitted_dirty ∪ frame_damage`）：
     - **预热 / 全帧回退态**：凡任一 `buffer_last_present_seq[j].is_none()`、或非 FIFO 跳跃导致 `present_seq - last_seq[cur] > B - 1`、或本次 `SyncInterval == 0`、或透明合成表面、或合并后 `R_cur` 矩形数/面积占比超阈值、或局部 `Present1` 返错时，整帧传输 `PersistentTarget` → `cur = GetCurrentBackBufferIndex()`（8-bit 走 `CopyTextureRegion`，`LinearExtendedFP16` 走全屏输出 Pass）并调用全帧 `Present1(DirtyRectsCount = 0)`；成功后 `present_seq += 1`、`uncommitted_dirty.clear()`；若为 `SyncInterval == 0` 则执行共享重置，否则入队 `committed_damage_ring.push(present_seq, effective_damage)` 并置 `buffer_last_present_seq[cur] = Some(present_seq)`。
     - **热态局部呈现（`SyncInterval >= 1`）**：当全部 `B` 缓冲均已预热、`present_seq - last_seq[cur] <= B - 1` 且 `effective_damage` 非空时，计算当前缓冲与 `PersistentTarget` 的精确差分并集 `R_cur = effective_damage ∪ ⋃_{s = last_seq[cur] + 1}^{present_seq} committed_damage(s)` 并合并夹紧至交换链边界：若夹紧后为空则跳过本次呈现（避免空数组触发 `DXGI_ERROR_INVALID_CALL`）；若矩形数或面积超阈值则退回全帧态；否则仅更新 `R_cur` 至 `cur`（8-bit 走 `CopyTextureRegion`，`LinearExtendedFP16` 以 `LoadOp::Load` 绑定后备缓冲并在 `R_cur` 剪裁矩形内执行输出 Pass，严禁 `LoadOp::Clear` 触碰 `R_cur` 以外像素），并将完全相同的 `R_cur` 作为 `pDirtyRects` 传给 `Present1`；成功后 `present_seq += 1`、仅入队 `effective_damage`、`buffer_last_present_seq[cur] = Some(present_seq)`、`uncommitted_dirty.clear()`。若 `PersistentTarget` 内发生像素搬移，搬移目标区必须计入 `effective_damage`。
   - 彻底摒弃仅支持 D3D11 互操作的 `IDCompositionTexture`。
3. **Win10 / Win11 兼容低延迟帧调度**：
   - `DCompositionWaitForCompositorClock` 与 `DCompositionBoostCompositorClock`（Win11 Build 22000+）严禁经 `windows` crate 静态导入，强制经 `LoadLibraryExW("dcomp.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)` + `GetProcAddress` 运行期动态解析；Win11 合成器时钟唤醒渲染后提交 `Present1` 仍使用 `SyncInterval >= 1` 以维持 `FLIP_SEQUENTIAL` 局部呈现基线。
   - Win10 自动回退至在独立后台节拍线程执行的 `DwmFlush` / 可等待对象（严禁阻塞 UI 主线程）；交互式拖拽缩放期继续遵循 [ADR-0094](0094-incremental-viewport-resize-and-native-dcomp-sync.md) 的非阻塞呈现与 2 ms 有界围栏模型。
4. **滚动解耦（`Tier-1S`）与广义 `NativeVisualPlan` 单一权威不变量**：
   - `Tier-1S` 滚动离载仅对满足以下全部条件的容器启用：无 `fixed`/`sticky` 后代、无滚动驱动样式或跨 `backdrop-filter` 域、无虚拟化 `For` 修订突变、且子表面在整数物理像素对齐矩形裁剪区内 100% 不透明、无跨边界混合/透明/圆角裁剪特效，配合 `Damage::Scroll` 边缘增量守住 [ADR-0078](0078-incremental-emit-and-damage-closed-encode.md) 的 0-LSB 像素等价；半透明或圆角裁剪容器回退单目标渲染。
   - `NativeVisualPlan` 只改变绘制所有权，完整 `Scene::display_list` 始终是命中测试、UIA、光标、IME 与离屏读回的唯一权威；共享确定性变换求值器 `(visual_id, frame_clock_time) -> Transform` 锚定 `DCOMPOSITION_FRAME_STATISTICS` 同源合成器时钟纪元；离屏读回路径显式禁用 DComp 离载省略，确保读回覆盖完整场景。

## 后果

- **局部呈现严格满足 DXGI 契约**：`pDirtyRects` 内 100% 像素刚由权威 `PersistentTarget` 覆写，`pDirtyRects` 外 0 像素被触碰且与当前帧逐比特一致，局部静止或光标闪烁场景的交换链拷贝带宽按脏区占比线性下降。
- **Win10/Win11 无静态导入兼容**：动态解析 Win11 合成器时钟使同一二进制在 Windows 10 上正常启动并安全回退，无需额外构建变体。
- **硬件兼容边界清晰**：`ResourceBindingTier >= TIER_2` 与 `HighestShaderModel >= SM 6.0` 双重门禁在设备枚举阶段显式筛选硬件并可控回退 WARP，避免运行时描述符表越界或 DXIL 创建失败。

## 考虑过的选项

- **继续使用 `FLIP_DISCARD` + 整帧拷贝**：每帧在 4K 下固定消耗 `66.36 MB` 双向拷贝带宽，高刷局部交互场景无法进一步压低功耗与显存带宽。拒绝。
- **采用 `IDCompositionTexture` 做零拷贝滚动或呈现**：需额外 D3D11/11on12 互操作路径，引入 `d3d11.dll` 依赖且受限于系统版本。拒绝。
- **静态导入 `DCompositionWaitForCompositorClock`**：在 Windows 10 上会导致进程启动期 PE 加载器找不到入口点直接失败。拒绝。
