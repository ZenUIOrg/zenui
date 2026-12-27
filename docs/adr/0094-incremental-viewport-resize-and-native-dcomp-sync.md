---
status: superseded-in-part
date: 2026-12-25
supersedes: [0042]
superseded_by: [0098]
---

# 视口增量级联布局与原生标题栏 DirectComposition 同步缩放

## 背景

[ADR-0042](0042-incremental-presentation-contract.md) 第 2 节将“viewport 尺寸或窗口 scale 变化”列为丢弃保留布局并全量重建的条件（第 4 条），同时早期的 Windows 宿主每帧按精确客户区重建交换链且仅在 `WM_SIZE` 之后同步绘制。在 240Hz 高刷新率显示器上拖拽调整带有原生系统标题栏（`WS_OVERLAPPEDWINDOW`）的窗口尺寸时，这两条设计叠加导致三类结构性瓶颈：

1. **CPU 侧 O(N) 整树重求值与全量 Taffy 重建**：每步 resize 丢弃整棵保留布局与样式结果，即使绝大多数元素既不使用视口单位也没有跨越 `@media` 断点。
2. **GPU 侧每帧 `ResizeBuffers` 管线排空**：像素级 `surface.configure` 迫使 DX12 设备排空在途帧并重建后备缓冲与 `PersistentTarget`。
3. **原生标题栏与客户区跨帧错位**：`win32k` 在 `WM_WINDOWPOSCHANGED` 之前就提交了新窗口外框与原生标题栏，若客户区要等到 `WM_SIZE` 才开始布局、编码并呈现，DWM 会把旧帧或空白边与新标题栏合图，产生明显的宽度断层与抖动。

ZenUI 明确不以“放弃原生系统标题栏、改用无边框自绘窗口”回避该问题，而是在保留 100% 原生 `WS_OVERLAPPEDWINDOW` 的前提下端到端重构视口缩放链路。

## 决策

本决策仅取代 [ADR-0042](0042-incremental-presentation-contract.md) 第 2 节全量重建条件中的第 4 条（viewport 尺寸或窗口 scale 变化），其余条款继续有效：

1. **视口与 DPR 变化走增量级联与局部布局（`layout_full_rebuilds == 0`）**：
   - `zenui-style` 在样式求值期通过 `ViewportUseScope` 动态记录 `ViewportUseFlags`（`WIDTH`、`HEIGHT`、`DPR`、`CONTAINER_UNIT`），并在 `CompiledSheet` 编译期提取 `ViewportMediaDeps`（编译期断点与动态条件集合，求值产出 `EvaluatedViewportMedia`）供按窗口跨帧复用。
   - `RetainedCascadeTree` 在 viewport 尺寸或 DPR 变化时仅重求值实际依赖视口/DPR、跨越 `@media` 断点或位于受影响继承/关系子树内的元素，并对带 `@container` 的页面在 Phase 1 前清除上一帧容器测量并重排 `@container` / `cq*` 依赖节点，保证与全量 `Scene::build_with` 的结果严格等价。
   - `CalcTaffyTree` 保留现有 Taffy 节点并仅标脏布局输入真正变化的节点、受影响包含块（含非根包含块提升的 out-of-flow 后代）及未缓存替换叶节点；`TextShaper` 通过三层缓存（L1 宽度命中、L2 跨宽度段解析复用、L3 `FontContext` 跨帧复用）消除连续折行缩放时的重复字体解析。
   - 缺失/断档 delta、根 key 序列变化、方向/文本缩放/字体资产代际变化与内部防御性不一致仍触发全量重建并计入 `layout_full_rebuilds`。
2. **叶节点纯变换增量发射（Tier 1C）与 GPU 零分配规划**：
   - 在布局与层叠结构不变、滚动容器内容范围不受影响、`transform-origin`/`transform-box` 目标未变且非 `scroll-snap-align` 目标的前提下，叶节点纯变换动画走 Tier 1C 原地更新 `TransformTree` 与展示列表边界；混合 SDF 帧延迟分配深度附件（`depth_view: None`）并复用 `SdfPlannerScratch`。
3. **原生标题栏（`WS_OVERLAPPEDWINDOW`）DirectComposition 两阶段缩放呈现**：
   - 宿主直接拥有每窗口 DirectComposition 视觉树（`DCompositionCreateDevice2` + `CreateTargetForHwnd(hwnd, false)`）：根视觉下挂载 `4×4` 按 4096 倍放大至 `16384×16384` 的主题纯色防闪烁底衬视觉与顶层 `wgpu` DXGI `DxgiFromVisual` 主内容视觉（`PresentMode::Mailbox`、3 缓冲、`Dx12UseFrameLatencyWaitableObject::DontWait`、最近邻硬边采样与可复用 `IDCompositionRectangleClip`）。
   - 模态拖拽缩放（`WM_ENTERSIZEMOVE`）期间主交换链采用 512px 分桶扩容（`+256px` 余量），跳过 `PersistentTarget` 直写分桶交换链以消除桶内 `ResizeBuffers`；退出拖拽或因 `WM_CANCELMODE`、`WM_CAPTURECHANGED`、`WM_KILLFOCUS` 提前结束时统一收缩回精确客户区、恢复 `PersistentTarget` 并重臂动效节拍。
   - 缩放消息按两阶段锁步推进：`WM_WINDOWPOSCHANGING` 在尺寸变化时附加 `SWP_NOCOPYBITS`；阶段一 `WM_NCCALCSIZE`（`DefWindowProcW` 之后）按 OS 算出的精确新客户区预建场景（含行窗口同步）、提交 GPU 并经每设备可复用 `ID3D12Fence` 进行有界 2ms 等待以尽量在提交前完成光栅化；阶段二 `WM_WINDOWPOSCHANGED`（`DefWindowProcW` 之前）校验尺寸/DPI 一致后原子执行 `Present`、更新裁剪矩形并 `IDCompositionDevice::Commit()`；随后的 `WM_SIZE` 若几何、DPI、快照与环境代际均未变化且新交换链已完成首帧呈现则直接去重跳过，否则按真实客户区兜底重绘。拖拽期间同步抑制悬停两遍收敛与独立 VBlank/动效定时器（保留动效时钟随缩放帧推进）。
4. **确定性缩放性能门禁**：
   - 新增 `resize_60f` 固定负载与基线，在全部机器上强制执行硬计数上限（`layout_full_rebuilds == 0`、`styles_resolved <= 8`、`layout_nodes_recomputed <= 16`、`allocations <= 4,000`）。

## 后果

- 窗口尺寸与 DPR 变化不再出现在 `layout_full_rebuilds` 的正常触发条件中；增量级联与全量构建的逐元素几何/样式等价性由专用场景与布局差分测试守卫。
- 宿主在设备丢失重建时须按严格析构顺序先释放暂存帧与主/底衬 surface，再销毁旧 `DCompWindowState`（含 `IDCompositionTarget`）与 `ID3D12Fence`，再为同一 HWND 重建目标，避免 `DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED`。
- 采用 DirectComposition 视觉交换链的代价是 RenderDoc 无法直接抓取该窗口交换链。

## 考虑过的选项

- **改用无边框自绘标题栏规避系统非客户区同步**：放弃了 Windows 原生标题栏外观、系统菜单、Snap Layouts 与高对比度系统边框一致性，不符合 ZenUI 原生桌面定位，拒绝。
- **继续保留 ADR-0042 的视口全量重建并仅优化宿主交换链**：复杂页面每步拖拽仍需全树级联与整树 Taffy 重建，无法满足 240Hz `< 1.5ms` CPU 帧预算，拒绝。
- **拖拽期无限阻塞等待 GPU 完成**：在重负载或 WARP 适配器下会拖慢 Win32 模态循环，因此限定为非 WARP 路径的有界 2ms `ID3D12Fence` 等待并在超时或尺寸改写时安全回退。
