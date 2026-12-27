---
status: superseded-in-part
date: 2026-12-22
supersedes: [0087]
superseded_by: [0096, 0097]
---

# 统一 WGSL Render-Graph v2：`mask-*` 与 `backdrop-filter` 合成架构

## 背景

[ADR-0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md) 确立了零 Fork `vello_gpu 0.4.0` 与 ZenUI 自研 `#![forbid(unsafe_code)]` WGSL Render-Graph 滤镜合成架构，并将 CSS `mask-*` 与 `backdrop-filter` 延后至 S09，同时在 S05 的 `EffectTree` 中将 `isolation: isolate`、非 `none` `transform` 与 `<overlay>` 根暂记为 `is_backdrop_root = true`。

进入 S09 落地阶段后，针对 `vello_gpu 0.4.0`、`wgpu 30.0.2` 与 W3C Filter Effects 2 / CSS Masking 1 规范的源码核验确认了四项事实：

1. **`vello_gpu 0.4.0` 仍无原生多图层蒙版或背景滤镜原语**：`vello_gpu::Scene::push_layer` 仅支持单一路径裁剪、混合模式、不透明度与单原语模糊/阴影，无法表达多图层 `mask-mode`（`alpha`/`luminance`）、四算子 `mask-composite`（`add`/`subtract`/`intersect`/`exclude`）或任意 `backdrop-filter` 滤镜链。
2. **`TargetInit::SrcOver` 已原生可用**：`vello_gpu 0.4.0` 的 `RenderOptions::target_init` 原生支持 `TargetInit::SrcOver`（映射至 `wgpu::LoadOp::Load`），允许在不清除既有目标内容的前提下分段向同一离屏表面增量光栅化波次片段，无需分叉上游 crate。
3. **ADR-0087 的临时 Backdrop Root 触发集过宽**：按 W3C Filter Effects 2 §4.1，`<overlay>`（弹出层、对话框与下拉菜单玻璃背板）、纯 `transform` 与 `isolation: isolate` **不**建立 Backdrop Root；若沿用 ADR-0087 的临时标记，浮层玻璃毛玻璃效果将无法采样下方页面内容。
4. **S07 持久纹理局部编码需精确区分 `mask` 与 `backdrop-filter`**：`mask` 仅依赖元素自身子树，可原生复用 S07 离屏槽位局部编码；`backdrop-filter` 依赖同一 Backdrop Root 内先绘像素，当脏区仅落在与之严格不相交的兄弟区域时仍可保留局部编码快路径，仅当脏区落入任一 `backdrop-filter` 反向输入采样域时才需传递扩散并回退整帧波次执行。

## 决策

部分取代 [ADR-0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md) 中关于「将 `mask-*` / `backdrop-filter` 保持 `Deferred("S09")`」及「将 `isolation: isolate`、`transform` 与 `<overlay>` 根标记为 `is_backdrop_root`」的条款（保留其零 Fork `vello_gpu 0.4.0`、统一 WGSL Render-Graph 与 10 个标准滤镜函数条款），确立 S09 统一 WGSL Render-Graph v2 架构：

- **保持原版 `vello_gpu 0.4.0` 零 Fork，扩展自研 WGSL Render-Graph 至 v2（`crates/render/src/gpu/{mask_pipeline,backdrop_graph,backdrop_plan,filter_schedule}.rs`、`crates/render/src/paint/mask.rs`）**：
  - 全链路维持 `#![forbid(unsafe_code)]`，复用 `filter.wgsl` 的 `SlotHeader` / `load_texel` / `sample_bilinear`、`FilterPipelines` 共享动态 Uniform 缓冲与 60 帧闲置显存回收策略。
  - 新增 3 条最小化 WGSL 片元管线：`MaskComposite`（逐像素提取 `alpha` 或预乘亮度 `dot(p.rgb, luma)` 并执行 `Set`/`Add`/`Subtract`/`Intersect`/`Exclude`）、`ApplyMask`（以累积蒙版覆盖率调制离屏内容）与 `AffineSample`（用于旋转/轴对齐 `EdgeMode::Clamp` 背景抽取及最终 1:1 拷屏，最终拷屏使用独占静态 96 B Uniform 缓冲，绝不与帧内动态暂存冲突）。
- **多图层 CSS `mask-*` 精确合成与单源渐变复用**：
  - `zenui-style` 在 resolve 阶段将全部 8 个标准蒙版长手（`mask-image`/`mask-mode`/`mask-composite`/`mask-origin`/`mask-clip`/`mask-repeat`/`mask-size`/`mask-position`）与 `mask` 简写求值为稀疏装箱的 `MaskLayers`（全默认或单层 `none` 时折叠为 `None`，`ComputedStyle` 零常驻体积增量；支持 `currentColor`/forced-colors 模板重算、按 `mask-image` 层数截断/循环规范化，以及 `mask-position`/`mask-size` LCM 连续插值）。
  - 光栅化复用 `paint::gradient::paint_tiled_image_layer` 单源管线，按声明逆序（`N-1 -> 0`）逐层写入 `mask_layer_tex` 并在 `mask_accum_{a,b}` 上乒乓合成；混合层中的 `none` 保留为全透明黑层参与 `mask-composite`；严格执行 `filter -> mask -> clip-path -> opacity -> mix-blend-mode -> 祖先裁剪` W3C 顺序。
  - CSS Masking 1 语义：活动 `mask` 建立层叠上下文与 Backdrop Root，但**不**建立 `position: fixed` 包含块，且为纯视觉调制，不裁剪命中测试或 UIA 边界。
- **精确 W3C Filter Effects 2 Backdrop Root 与依赖波次合批（Dependency Wave Batching）**：
  - `classify_element_effect_roles` 严格按 W3C Filter Effects 2 仅对 `opacity < 1`、`filter`、`backdrop-filter`、`mask`、`clip-path` 与 `mix-blend-mode != normal` 标记 `is_backdrop_root = true`；`<overlay>`、`transform`、`isolation: isolate`、`z-index` 与 `container-type` 建立层叠上下文隔离，但不阻断外层背景透传。
  - `backdrop-filter` 建立层叠上下文、Backdrop Root 与 `position: absolute` / `position: fixed` 包含块（含恒等如 `blur(0px)` 及过渡期 `AFFECTS_FIXED_CB` 保活）；`backdrop-filter` 在元素外阴影之后、自身背景之前绘制并裁剪至元素本地圆角边框盒，确保自身外阴影绝不渗入背景采样。
  - 每个 Backdrop Root 按严格绘制顺序将直属活跃 `backdrop-filter` 消费者按反向输入采样域（边框盒外扩 `world_input_outset`）划分为最少依赖波次：互不依赖的卡片合批进同一波次单次货架打包与 `EdgeMode::Clamp` 滤波，重叠玻璃（glass-over-glass）与夹层几何自动拆分为前后波次；轴对齐 1:1 光栅化零糊边，旋转/斜切元素在预旋转局部缩放空间执行各向异性 `EdgeMode::Clamp` 滤波；无根级未隔离混合时通过 `TargetInit::SrcOver` 原地增量续绘，存在根级未隔离混合时自动在同深度乒乓表面间通过 `seed_backdrop_tex` 无损传递底层像素；嵌套 Backdrop Root 按深度递归至独立离屏表面后，作为常规离屏槽位执行自身 `filter`/`mask` 并贴回父级；同元素同时声明 `backdrop-filter` 与 `mask`/`filter`（渐进模糊）在同一离屏槽位内自然组合。
- **S07 增量发射、传递性 damage 与局部编码协同**：
  - `PaintCache::diff` 与 `diff_incremental` 均按绘制顺序执行 `expand_backdrop_damage`，将命中 `backdrop-filter` 反向输入域的底层脏区传递扩散至受影响及下游重叠玻璃卡。
  - `plan_partial_encode` 原生支持纯 `mask` 元素的局部编码；对含 `backdrop-filter` 的页面，当有效脏区与全部 `backdrop-filter` 输入域及嵌套 Backdrop Root 严格不相交时保留局部编码快路径，相交时自动回退整帧波次执行，并与 `planned_encode_ops` / `planned_encode_ops_for_target` 保持逐操作一致。
- **能力矩阵与 Tailwind 前端收敛边界**：
  - `CapabilityMatrix::CURRENT` 移除全部 `Deferred("S09")` 项；`mask-type`（仅限 SVG `<mask>`）、`url()` / `image-set()` / `cross-fade()` 与独立 `-webkit-backdrop-filter` 保持显式 `Unsupported`（含 `@supports` 与 `var()` IACVT 闭默认拒绝）。
  - `zenui-tailwind` 放行全部 S09 工具类与 `--tw-backdrop-*` / `--tw-mask-*` 槽位，并在 `CURRENT` 下沉时自动剥离与同规则标准 `backdrop-filter` 成对生成的 `-webkit-backdrop-filter` 伴随声明（不改动锁定的 `corpus`/`data` 向量资产）。

## 后果

- **完整 S09 视觉能力与零 Fork 维持**：在不引入任何 `unsafe` 代码或第三方依赖变动的前提下，完整交付多图层 CSS `mask-*` 与 CSS `backdrop-filter`（含浮层玻璃、屏幕边缘无暗晕、旋转滤波、嵌套 Backdrop Root 与渐进模糊），且无 `backdrop-filter` 的常规帧零额外开销。
- **波次提交开销**：仅在存在活跃 `backdrop-filter` 的帧内按依赖波次与嵌套 Backdrop Root 深度提交离屏子编码器，空闲 60 帧后自动归还所有池化表面与图集纹理。
- **全工作区能力一致性**：`CapabilityMatrix::CURRENT` 已消除所有 S09 占位条目，Tailwind v4.3.5 `backdrop-*` 与 `mask-*` 工具族可直接端到端编译渲染。

## 考虑过的选项

- **分叉 `vello_gpu` 并在其内部着色器图调度器中增加 `CopyBackdrop` 与 `MaskComposite` 指令**：可减少跨波次 `queue.submit` 次数，但需持续维护约 3.5 万行上游代码分叉、改动 GPU 内存布局并阻碍未来发布 crates.io。
- **将 `backdrop-filter` 限制为无旋转轴对齐或退化为全屏单次快照（忽略重叠玻璃与嵌套 Backdrop Root）**：会在 glass-over-glass、夹层元素、旋转组件与 `opacity < 1` 容器下产生肉眼可见的错误采样，无法满足 W3C Filter Effects 2 语义。
- **在 CPU 侧光栅化蒙版或背景模糊再上传纹理**：每帧像素回读与 CPU 模糊会破坏交互帧率并破坏纯 GPU 合成模型。
