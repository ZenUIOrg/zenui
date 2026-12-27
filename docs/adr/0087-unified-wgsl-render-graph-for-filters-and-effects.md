---
status: superseded-in-part
date: 2026-12-20
supersedes: [0077]
superseded_by: [0090, 0096, 0097]
---

# 统一 WGSL Render-Graph 滤镜与效果合成架构

## 背景

[ADR-0077](0077-paint-groups-and-transform-aware-hit-testing.md) 确立了绘制组、层叠上下文与变换感知几何消费者模型，并在滤镜实现条目中假设通过 `vello_gpu` 单原语滤镜层串联滤镜链、仅额外为颜色矩阵挂接独立着色器，同时指出 `mask` 与 `backdrop-filter` 需待上游或分叉解决。

在落实 S05（`filter`、`mix-blend-mode`、`background-blend-mode` 与层叠上下文隔离）时，对锁定版本 `vello_gpu 0.4.0` 与 `vello_gpu_shaders 0.4.0` 的源码核验得出四项硬约束：

1. **混合与隔离已原生完备**：`vello_gpu 0.4.0` 在 GPU 侧完整实现 16 种 W3C CSS `<blend-mode>` 与 `Compose::PlusLighter`（`mix-blend-mode: plus-lighter`），并支持 `push_layer(None, ...)` 隔离组与根层自动混合目标。
2. **滤镜原语缺口与坐标缺陷**：`vello_gpu 0.4.0` 仅提供单原语 `GaussianBlur` / `DropShadow` / `Offset` / `Flood`，缺失 `ColorMatrix` / 色彩传递原语（CSS 10 个标准滤镜函数中占 8 个）与多原语 `FilterGraph`；其高斯模糊沿屏幕轴执行且边界固定透明（忽略 `edge_mode`），中间图集跨帧只增不缩，且 `push_layer(Some(clip), ..., Some(filter))` 在非零 `source_shift` 下存在裁剪错位。
3. **混合双引擎会导致过渡跳变与 S09 返工**：若让纯 `blur`/`drop-shadow` 走 `vello_gpu` 屏幕轴滤镜、带色彩函数时切换到自研局部空间着色器，同一 `filter` 属性在过渡或叠加色彩函数时会产生肉眼可见的引擎跳变；且未来 S09 的 `backdrop-filter` 必须支持 `EdgeMode::Clamp`，无法复用 `vello_gpu` 的固定透明边界模糊。
4. **多 pass 复用 `vello_gpu::Renderer` 的同步契约**：`vello_gpu` 在 `Renderer::render` 的前后钩子中通过 `queue.write_texture` 与即时 `queue.submit` 维护字形图集，因此多个子场景不可共享同一个未提交的 `CommandEncoder`。

## 决策

部分取代 [ADR-0077](0077-paint-groups-and-transform-aware-hit-testing.md) 中关于「用 `vello_gpu` 单原语嵌套图层串联 CSS `filter` 链」的条款（保留其绘制组、层叠上下文、damage 与变换感知几何消费者的全部其余条款），确立 S05 及后续 S09 的效果合成架构：

- **保持原版 `vello_gpu 0.4.0` 零 Fork**：锁定 crates.io 上游 `vello_gpu 0.4.0` 与 `wgpu 30.0.2`，不在仓库外维护 3 crate 分叉，避免长期变基负担与未来发布 crates.io 阻塞。
- **CSS `filter` 统一走 ZenUI WGSL Render-Graph 合成器（`crates/render/src/gpu/filter_{pipeline,graph}.rs`、`filter.wgsl`）**：
  - `zenui-style` 在 resolve 阶段将全部 10 个标准 `<filter-function>` 求值为定点 `FilterOp`（含 `currentColor` 与 forced-colors 模板重算），帧路径零字符串重解析；`filter: url(...)` 继续在 `CapabilityMatrix::CURRENT` 下显式拒绝。
  - 整帧无非恒等 CSS `filter` 时走零额外开销快路径（不分配纹理池、不额外提交命令编码器），空闲达阈值（60 帧）或窗口缩放时自动释放池化离屏纹理。
  - 存在活跃 CSS `filter` 时，按滤镜嵌套深度自底向上分批：同深度滤镜 slot 按货架打包（shelf-pack，含 2px 隔离带）合批进单张离屏图集，每张图集页使用独立 `CommandEncoder` 执行一次 `vello_gpu` 光栅化 + WGSL 后处理链并立即 `queue.submit`，彻底消除字形图集跨编码器竞态。
  - 轴对齐元素在物理像素网格 1:1 光栅化与滤波（贴回使用 `ImageQuality::Low`，文字零糊边）；旋转/斜切元素分解至预旋转局部缩放空间执行各向异性模糊与斜向阴影，再以残余仿射矩阵（`ImageQuality::Medium`）合成回父场景。
  - 大尺寸或部分离屏元素采用「自顶向下可见输出裁剪 + 滤镜链反向输入依赖传播」确定最小 slot 矩形，超过设备纹理上限时按统一比例降尺；连续色彩算子按 16 个一批合并进单次片元着色器 pass，严格按 W3C Filter Effects 1 逐算子反预乘、sRGB `[0, 1]` 夹紧再预乘，透明像素严格保持零 alpha；大半径高斯模糊通过有界 2× 降采样金字塔（最多 5 层）执行。
  - 离屏渲染跳过祖先裁剪与本组 `clip-path`/`opacity`/`mix-blend-mode`（保留自身与后代 `overflow`），回贴父场景时按严格 W3C 顺序施加 `filter → clip-path → opacity → mix-blend-mode → 祖先裁剪`。
  - S03 的 `box-shadow` 与 `text-shadow` 维持现有 `vello_gpu` 滤镜层不变，保护 S03 金图与零额外提交开销。
- **混合模式与层叠隔离直接走 `vello_gpu 0.4.0` 原生 GPU 管线**：
  - `mix-blend-mode` 支持 16 种标准模式与 `plus-lighter`（拒绝 `plus-darker`）；`background-blend-mode` 支持多层逗号列表的 16 种标准模式（拒绝 `plus-lighter` / `plus-darker`），背景组在存在非 `normal` 层时以单一隔离层包裹，避免与元素后方内容混合。
  - 所有 CSS 层叠上下文在 `EffectTree` 上标记 `isolation = true`，其中符合 CSS Filter Effects 2 Backdrop Root 触发条件的节点（`opacity < 1`、`clip-path`、`isolation: isolate`、非 `none` `transform`/`filter`、`mix-blend-mode != normal` 与 overlay 根，不含纯 `z-index` 或 `container-type`）同步标记 `is_backdrop_root = true`；`EffectTree::finalize` 在隔离边界吸收后代未隔离混合，仅在子树实际存在混合后代时才为隔离组分配 `vello_gpu` 离屏图层（无混合后代零 GPU 成本）。当根层存在未隔离混合后代时，先绘视口底色使顶层混合与窗口 `palette.background` 作用。
  - 声明非 `none` `filter`（含恒等 `blur(0px)`）的元素按 CSS Filter Effects 1 建立层叠上下文与 `position: absolute` / `position: fixed` 包含块；滤镜四向外扩仅扩大绘制可见性与 `PaintCache` damage 脏区，不改变布局、命中测试或 UIA 边界。
- **面向 S09 的平滑复用边界**：
  - WGSL 模糊与缩放管线内置 `EdgeMode::{Transparent, Clamp}` 参数，S05 仅启用 `Transparent`，`Clamp` 供 S09 `backdrop-filter` 直接复用；`backdrop-filter`、`-webkit-backdrop-filter`、`--tw-backdrop-*` 与 `mask*` 在 S05 中继续严格保留 `Deferred { step: "S09" }` 门禁，运行期绝不触达 `vello_gpu` 的 `unimplemented!()`。
  - 若未来在重度嵌套滤镜或深层重叠 `backdrop-filter` 场景实测出明显的提交或显存瓶颈，可随时在不改动样式 IR、属性树、damage 与测试契约的前提下，将 `crates/render/src/gpu/` 内部替换为上游新版本 `vello_gpu`、受控分叉或自研合成器。

## 后果

- **单一真相源与更高规范精度**：全部 10 个标准 CSS `filter` 函数共享同一套 `#![forbid(unsafe_code)]` WGSL 管线，无双引擎过渡跳变，且获得旋转各向异性滤波、逐算子 sRGB 夹紧与空闲显存回收能力。
- **额外提交与双池权衡**：常规无滤镜帧零开销；存在滤镜的帧按嵌套深度每张离屏图集页增加 1 次 `queue.submit`，且离屏纹理池独立于 `vello_gpu` 内部层池（显存不共享）。
- **S09 复用就绪**：同一 Render-Graph、纹理池、槽位隔离带与 `EdgeMode::Clamp` 管线可直接承接 S09 的 `mask` 与 `backdrop-filter`。

## 考虑过的选项

- **沿用 ADR-0077 混搭路线（`vello_gpu` 管 `blur`/`drop-shadow`，外挂独立色彩着色器）**：同一 `filter` 属性在纯模糊与混合链之间切换引擎会产生过渡跳变，仍需自写完整 WGSL 模糊/阴影以支持任意滤镜链，且 S09 仍需推倒重构。
- **立即分叉并长期维护 `vello_gpu` / `vello_common` / `vello_gpu_shaders`**：可换取单 `CommandEncoder` 调度与共享图集，但需扩展 `GpuFilterData` 布局并改写复杂的偶奇层纹理调度器，带来约 3.5 万行快迭代上游代码的长期变基负担并阻碍未来发布 crates.io。
- **替换底层 2D 渲染引擎（如 Skia）**：破坏纯 Rust 与 `#![forbid(unsafe_code)]` 约束（[ADR-0003](0003-native-renderer-stack.md)），迁移成本与平台构建复杂度不可接受。
