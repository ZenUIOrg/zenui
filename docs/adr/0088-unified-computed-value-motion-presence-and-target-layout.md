---
status: superseded-in-part
date: 2026-12-20
superseded_by: [0091, 0093]
---

# 统一计算值动效引擎、渲染器托管 Presence 与缓存目标布局

## 背景

[ADR-0079](0079-motion-on-computed-values.md) 确立了计算值动效的顶层原则：动效是 `Resolve` 之后的独立 `Animate` 阶段，覆盖 `paint` / `text` / `layout` / `discrete` 四类属性并在 Oklab 空间插值颜色，命中与 UIA 跟随当前帧几何，焦点显露与 overlay 放置消费目标几何，`@keyframes`、`@starting-style` 与 Presence 走同一阶段。

落地 S06（动效、`@keyframes`、`@starting-style`、Presence 与 `prefers-reduced-motion`）时，既有代码存在三处结构性摩擦：

1. **双动效引擎分叉风险**：旧封闭词表路径在布局之后通过 `StyleTrack`、`LoopAnimation`、`ResolvedStyle::interpolate_paint` 与 `Shadow::lerp` 执行后置 paint 插值；若保留这套后置轨道并在旁再建一套 CSS 过渡/关键帧引擎，同一元素同时带有旧 `transition-*`/`animate-*` 与新 CSS `transition`/`animation` 或布局属性时会出现双份时钟状态、sRGB 与 Oklab 色彩空间分裂以及不可预测的优先级竞争。
2. **Presence 退场需支持活体布局折叠且严格 `inert`**：旧 overlay 退出仅冻结上一帧 `DisplayList` 并做组级淡出/刚性平移，无法表达 `[data-ending-style]` / `[data-exiting]` 下的高度折叠（`h-0`）或网格手风琴（`grid-template-rows: 1fr -> 0fr`）动画；同时退出中的元素必须绝不进入 `Scene::elements`、命中测试、焦点顺序或 UIA，且内部无限循环子动画（如 `animate-spin`）不能阻塞卸载完成。
3. **布局动画期间的消费分流与跨帧悬停振荡**：每帧同时跑两遍完整 Taffy 布局（当前帧 + 目标帧）在无布局动画的常规帧上开销不可接受；另外，在 `:hover` 改变布局且带 `transition` 的场景下，静止指针在多帧间会出现「缩窄离开 → 反向展开重新命中 → 再次缩窄」的跨帧振荡，同时 `HoverConvergence` 的推测性 Pass 1/2 试探不能永久污染确定性动效轨道状态。

## 决策

在严格遵守 [ADR-0079](0079-motion-on-computed-values.md) 与 [ADR-0086](0086-css-compatibility-boundary-and-verification-profile.md) 的前提下，确立以下四项实现架构决策：

### 1. 单一前置 `Animate` 引擎（Scheme B）

- **唯一主链路 `Resolve → Animate → Layout → Emit`**：纯无状态插值与 `@keyframes` 求值数学集中在 `crates/style::cascade::animate*`（含基于 `crates/style::theme::oklch` `f64` 预乘 Oklab + powerless transparent 通道的颜色插值、四类属性插值、多列表补齐/对齐、奇异变换 50% 离散回退与 `steps()`/`linear()`/`cubic-bezier()` 缓动）；唯一有状态时间线引擎 `MotionEngine`（`crates/render/src/scene/motion_engine.rs` + `motion_pass.rs`）位于 `Resolve` 与 Taffy `Layout` 之间，按确定性时钟采样 `ComputedStyle`。
- **彻底删除旧双引擎**：旧封闭词表 `transition-*`、`animate-spin`/`animate-pulse` 与 overlay 进出场通过 `motion_legacy.rs` 投影进同一套 `MotionStyle` IR 并由 `MotionEngine` 驱动；删除 `StyleTrack`、`LoopAnimation`、`RadiusEndpoint`、`CascadeTransform::Matrix`、`SampledTransform::Blend`、`ResolvedStyle::interpolate_paint`、`Shadow::lerp` 及旧 sRGB 颜色插值，彻底消除双份动画状态与颜色空间分裂。
- **继承与 `currentColor` 同步**：元素自身动画后的继承属性（如 `color`、`font-size`）沿未显式覆写的后代传播并重算 `currentColor` 依赖（边框、文本、阴影、滤镜阴影、装饰线），确保父级动画颜色实时同步至后代。
- **CSS 规范细节对齐**：支持 CSS Transitions 1 反向缩短因子（reversing shortening factor）、`visibility` 非对称边界与 CSS Transitions 2 `transition-behavior: allow-discrete`；`@keyframes` 支持 `var()`、多停点、方向/迭代/填充模式/暂停与 `::before`/`::after` 伪元素；`zenui-tailwind` 保持纯 Tailwind v4.3.5 并在使用 `animate-spin`/`ping`/`pulse`/`bounce` 时按需附带官方内置 `@keyframes`。
- **减少动态与高对比度**：`reduced_motion || high_contrast` 跳过所有过渡、Presence 与无限循环，并将有限 `@keyframes` 直接落至终态且报告 `is_animating() == false`；同时 `@media (prefers-reduced-motion: reduce)` 与 Tailwind `motion-reduce:` 在级联求值中照常匹配。

### 2. 统一渲染器托管 Presence 与活体 `inert` 退出幽灵（Scheme P3）

- **1 帧原子入场**：首次挂载或 `display: none` 恢复呈现的元素，若声明了 `@starting-style`、`[data-starting-style]` 或 `[data-entering]`，在首帧内原子求值 before-change 样式与目标样式并立即启动过渡（零首帧闪烁）；全部有限入场动画结束后移除 `data-entering` 并上报完成，经 `Runtime::dispatch_overlay_motion` 向任意元素（不再限于 `<overlay>`）交付一次 `on:enterfinished`。
- **O(1) 门控活体布局退出幽灵**：仅对静态依赖分析命中 `PseudoStateFlags::PRESENCE_ENDING_STYLE | PRESENCE_EXITING` 的活跃元素保留最近一帧不可变 `SnapshotElement` 子树。节点离开活跃快照（卸载或 `<overlay open={false}>`）时注入 `data-exiting` 与 `data-ending-style`，干跑确认存在至少一条有限退出过渡/关键帧后创建 `inert` 活体退出幽灵。
- **活体布局与严格隔离**：退出幽灵每帧执行真实 `Resolve → Animate → Taffy → Emit`，完整支持高度折叠（`h-0`）、网格 `1fr -> 0fr` 与子树动画，仅把已绘条目嫁接至主 `DisplayList` 末尾（`scene_element_idx = None`），绝不进入 `Scene::elements`、命中测试、焦点顺序或 UIA 树；退出截止时刻仅取有限退出动画上限，内部无限循环子动画（如 `animate-spin`）绝不阻塞退出完成；退出中途同一 `NodeId` 重新进入活跃快照时立即撤销幽灵并保留 `MotionEngine` 轨道实现平滑反转；存活节点（如关闭态 `<overlay>`）在退场完成后收到一次 `on:exitfinished`，已卸载节点的幽灵在退场后安静清理而不触碰已释放 owner。

### 3. 缓存目标布局通道（Scheme L2）

- **无布局动画零额外成本**：当整帧不存在活跃的布局或文本属性动画时，不运行额外 Taffy 求解，`target_layout_rects` 保持为空，元素目标几何直接复用当前帧布局。
- **目标变化首帧求解并跨帧缓存**：仅当存在活跃布局/文本动画且目标布局输入变化时，求解一次目标 Taffy 布局并缓存 `target_layout_rects`，后续动画中间帧零额外 Taffy 成本直接复用。
- **几何消费者清晰分流**：命中测试、拖拽、滚动条、编辑 caret/selection、IME 与 UIA 边界消费当前帧动画几何；元素焦点显露（`Scene::scroll_offsets_to_reveal`，含各滚动容器由 L2 目标布局派生的目标最大显露偏移与目标本地内边距盒）与 `overlay` 锚点放置（`target_visual_bounds` / `target_world_transform`）消费 L2 缓存目标几何，杜绝动画期间焦点滚屏与弹层锚点抖动。

### 4. 事务性悬停收敛与跨帧振荡锁

- **`SceneCache` 动效检查点**：提供 `motion_checkpoint()` / `restore_motion_checkpoint()`（保留 `Ticker` 时钟读数，快照并回滚 `MotionEngine` 与 `MotionPresence` 状态），供 `zenui-windows` 与 `zenui-test` 在悬停两遍收敛的推测性 Pass 1/2 中无副作用试探并回滚。
- **跨帧静止指针振荡锁**：`HoverConvergence` 在既有单帧两遍检测基础上扩展静止指针跨动画帧循环历史检测，当静止指针因布局过渡导致命中在多帧间周期性往返翻转时，锁定稳定悬停目标并发出恰好一次 `HoverOscillationDiagnostic`，直至指针移动或外部状态变更自动解锁。
- **非动效 `scroll-*` 边界**：`scroll-snap-*`、`scroll-margin-*`、`scroll-padding-*`、`scrollbar-color`、`scrollbar-gutter`、`overscroll-behavior-*` 与 `scroll-behavior` 不属于本动效引擎范围，在 `CapabilityMatrix::CURRENT` 中继续显式保留 `Deferred { step: "S06" }` 门禁。

## 后果

- **零双引擎漂移**：旧封闭词表与新 CSS 动效、过渡、关键帧、Presence 共享唯一时间线引擎与 Oklab 色彩空间，不再出现过渡引擎切换跳变或两份时钟状态。
- **真实折叠退场与低常驻开销**：常规无布局动画帧零额外 Taffy 成本，非 Presence 元素零快照留存成本；Presence 退出支持真实高度/网格折叠且严格保持 `inert`。
- **可测试与确定性**：`SceneCache::advance` 与 `TestApp::advance_motion` 驱动唯一确定性时钟，动画中间帧、GPU 像素回读、Presence 生命周期事件与跨帧悬停振荡均可离线 100% 确定性复现。

## 考虑过的选项

- **保留旧后置 `StyleTrack`/`LoopAnimation` 并旁挂新 CSS 动效引擎**：会导致两套时钟、两套中断反转逻辑与 sRGB/Oklab 双色域分裂，长期维护与交互边界缺陷不可控，拒绝。
- **Presence 退出沿用仅冻结 `DisplayList` 的静态重播**：无法表达 `h-0`、`grid-template-rows: 1fr -> 0fr` 与子元素退出联动动画，无法满足现代组件库折叠退场需求，拒绝。
- **布局动画每帧无条件运行双遍 Taffy 布局**：在大量无布局动画的普通交互帧中浪费 2× 布局预算；采用 L2 缓存仅在布局动画活跃且目标变化首帧求解一次，兼顾精度与零常驻成本。
