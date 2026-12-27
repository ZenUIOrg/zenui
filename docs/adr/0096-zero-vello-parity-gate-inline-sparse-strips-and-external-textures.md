---
status: accepted
date: 2026-12-27
supersedes: [0003, 0033, 0087, 0090]
---

# `vello_gpu` 退休判据、内联 `SparseStrips` 与外部纹理句柄

## 背景

[ADR-0003](0003-native-renderer-stack.md) 选定 `vello_gpu` 作为首个原生绘制引擎，[ADR-0033](0033-external-renderer-composition.md) 通过 `vello_gpu::TextureId` 绑定外部纹理，[ADR-0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md) 与 [ADR-0090](0090-unified-render-graph-for-mask-and-backdrop-filter.md) 在零 Fork `vello_gpu 0.4.0` 之上构建了 WGSL Render-Graph v1/v2。

随着常规 UI 图元逐步由解析 SDF、原生图集与自研 WGSL 管线承接，`vello_gpu 0.4.0` 已成为运行期保留 `wgpu`/`naga`、跨波次多次 `queue.submit` 以及双份纹理池的主要来源。但 `vello_gpu` 当前仍独自承载 9 项受 `crates/render/tests/gpu.rs`、`crates/render/tests/gpu_suites/*` 与 `crates/render/tests/renderer_probes.rs` 保护的上线能力：

1. 离屏 `filter` / `mask` / `backdrop-filter` 槽位内容光栅化；
2. 16 种 W3C `<blend-mode>`、`Compose::Plus` / `Compose::PlusLighter` 与任意深度嵌套隔离层；
3. 多色标、径向、锥形、重复与平铺 CSS 渐变；
4. `background-clip: text` 的 `SrcIn` 合成；
5. `CBDT/CBLC/sbix` 位图 Emoji 与完整 `COLRv1` 彩色字形；
6. 模糊 `text-shadow` 与 `::selection` `EvenOdd` 挖空；
7. 任意 `clip-path` 对常规图元与文本的裁剪；
8. 点线、双线、浮雕边框与波浪文本装饰线；
9. [ADR-0033](0033-external-renderer-composition.md) 外部纹理绑定与叠加合成探针。

若在替代能力未齐备前移除 `vello_gpu`，将造成视觉回归或迫使测试降级；反之，若不确立明确的原生替代架构与可机械判定的退场门禁，引擎会长期停留在双后端分裂状态。

## 决策

部分取代 [ADR-0003](0003-native-renderer-stack.md) 中依赖 `vello_gpu` 绘制的条款、部分取代 [ADR-0033](0033-external-renderer-composition.md) 中经 `vello_gpu::TextureId` 绑定外部纹理的条款（保留其原型退役与 `LoadOp::Load` 双纹理合成探针记录），以及部分取代 [ADR-0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md) 与 [ADR-0090](0090-unified-render-graph-for-mask-and-backdrop-filter.md) 中“保留 `vello_gpu 0.4.0` 与依赖其 `TargetInit::SrcOver`/内部混合层”的条款（保留其 `#![forbid(unsafe_code)]` WGSL 渲染图、10 项滤镜函数、W3C Backdrop Root 与依赖波次语义）：

1. **先 100% 能力齐备，后删除 `vello_gpu`（Zero-Vello Parity Gate）**：
   - 在全部 9 项能力完成原生替代并建立“9 能力 → 回归测试”映射清单之前，禁止从依赖图移除 `vello_gpu`。
   - 退场硬门禁定义为：同时从 normal 与 dev 依赖图中彻底移除 `vello_gpu` 与 `vello_gpu_shaders`，完成全部直接引用点（含 `renderer_probes.rs`、`gradient_tests.rs`、所有 `vello_gpu` 源码引用与 `vello_initialized()` 断言）迁移，且 `cargo test -p zenui-render --all-targets`（覆盖 `gpu.rs`、`gpu_suites/*`、`renderer_probes.rs` 与全部 crate 内单测）与 `cargo test --workspace --no-run` 100% 通过。
2. **任意 2D 矢量与裁剪原语：带完整画刷表的内联 `SparseStrips` + 嵌套 `R8Unorm` 裁剪栈**：
   - 复用 `#![forbid(unsafe_code)]` 的 `vello_common::StripGenerator` 生成稀疏带，采用 24 字节紧凑 `GpuStrip` 实例布局（`x, y, w, h: u16×4`、`alpha_offset: u32`、`paint_idx_and_kind: u32`、`clip_slot_and_flags: u32`、`layer_meta: u32`），alpha 覆盖率流经只读存储缓冲绑定，直接与解析 SDF、图像、文本共享同一波次 `RenderPass` 按序绘制，彻底消除 Pre / Vello / Post 三阶段拆分。
   - 支持纯色、1D FP16 LUT 多色标 Oklab 线性/径向/锥形渐变、图像画刷与描边路径；所有常规图元与 `SparseStrips` 管线统一支持可选嵌套 `R8Unorm` 裁剪掩码槽位，覆盖任意 `clip-path`、`::selection` `EvenOdd` 挖空、复杂边框与波浪装饰线。
3. **多页 Shelf-LRU 图集与原生彩色字形**：
   - 一步建成按格式分离的多页 Shelf-LRU 纹理图集（`R8Unorm` 灰阶字形/图标、`Rgba8Unorm` 空间 `(left, center, right)` LCD 掩码、`Rgba8Unorm`/`Rgba16Float` 彩色字形与图像），带帧内 pinning 与代际校验，移除 CPU 全量镜像副本。
   - `CBDT/CBLC/sbix` 经 `skrifa::bitmap` 与 PNG 解码直接写入彩色图集（补齐 `sbix` 端到端像素渲染测试）；`COLRv1` 经自研 `skrifa::color::ColorPainter` 光栅化至彩色图集（超大动态字形或复杂混合走 `SparseStrips` 图层栈）；同步补齐 `FontEmbolden` 轮廓扩张、缺字豆腐块与离屏模糊 `text-shadow`。
4. **原生隔离图层栈与 UNORM / FP16 分离的 `Compose::Plus` / `Compose::PlusLighter` 契约**：
   - 自研任意嵌套深度的离屏隔离图层池，完整实现 `SrcOver`、`SrcIn`（承接 `background-clip: text`）与全部 16 种 W3C 混合模式。
   - 显式区分两类加色合成语义：`Compose::Plus` 对 RGB 保持不夹紧相加、Alpha 强制夹紧 `min(a_s + a_d, 1.0)`；`Compose::PlusLighter` 对 RGB 与 Alpha 双向强制夹紧 `min(vec4(1.0), s + d)`。固定功能 `One / One / Add` 仅允许在自动夹紧 `[0, 1]` 的 UNORM 目标使用；在 `Rgba16Float` 目标上必须走乒乓离屏快照着色器混合路径执行显式夹紧（绝不采样当前绑定的颜色附件），并配 FP16 RGB/Alpha 溢出与共享边渐变合批回归测试。
5. **以 `ExternalTextureHandle` / `SurfaceLease` 取代 `vello_gpu::TextureId`**：
   - 外部纹理与未来的 `<canvas>` / 3D / 视频内容叶统一经 `zenui-gpu` 的不透明代际安全 `ExternalTextureHandle` 与 `SurfaceLease` 绑定，显式声明 alpha 约定、色彩空间、源裁剪、朝向、跨队列围栏、同适配器校验与丢失失效语义，严禁参与瞬态别名堆；`sdf_image` 与隔离管线原生采样外部纹理，替代 `vello_gpu::TextureId` 并承接 `renderer_probes.rs`。

## 后果

- **零功能降级退场**：9 大上线能力在删依赖前即被现有完整 GPU 回归套件与新增探针逐项锁定，消除“先删引擎、后补缺口”的回归风险。
- **跨后端解耦完成**：移除 `vello_gpu` 后，渲染层不再依赖其内部提交钩子、字形图集与 `wgpu` 直绑接口，为 Render-Graph v3 单次提交与原生 DX12/Metal/Vulkan 后端扫清前置依赖。
- **保留纯安全 Rust 边界**：`vello_common::StripGenerator`、多页图集、隔离层栈、渐变与彩色字形光栅化全部留在 `#![forbid(unsafe_code)]` 的 `zenui-render` 内。

## 考虑过的选项

- **用 `vello_cpu` 紧包围盒离屏光栅化回退替代 `vello_gpu`**：每帧 CPU 光栅化 + 纹理上传带宽受限，难以应对高频动画、大面积复杂路径、高刷滚动与 4K 隔离层，且无法统一共享波次内 GPU 渲染管线。拒绝。
- **采用 Rive PLS / ROV 作为主矢量引擎**：桌面 IMR GPU 上像素局部存储/光栅顺序视图存在显著串行化惩罚与跨平台驱动缺口，且顺时针绕序约束破坏 CSS/SVG `EvenOdd` 语义。拒绝。
- **保留 `vello_gpu` 仅替换外层 `wgpu`**：`vello_gpu 0.4.0` 强耦合 `wgpu` 与运行时 `naga` 着色器编译，且在渲染前后钩子中即时 `queue.submit`，无法在不分叉上游数万行代码的前提下迁移至独立原生后端。拒绝。
