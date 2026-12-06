---
status: accepted
date: 2026-12-06
supersedes: [0052]
---

# 计算值上的动效与布局过渡

## 背景

ADR 0052 只允许 paint 过渡，并把"动画布局本身"列为非目标。shadcn 的 `transition-[width]`、`grid-template-rows` 折叠与 `transition-colors` 需要布局与颜色过渡；颜色今天在 RGBA 里插值（`crates/render/src/scene/style.rs:264-272`），CSS 默认在 Oklab 插值。

## 决策

- 动效是 resolve 之后的独立阶段：animate 在相邻两个 `ComputedStyle` 之间按属性插值，产出当前帧的 `ComputedStyle`；`resolve` 本身不读时间。
- 可动画属性分四类：paint、text、layout、discrete。discrete 属性在 50% 处切换。
- 颜色在 Oklab 插值。
- 布局属性过渡每帧重排受影响子树；命中与 UIA 跟随当前帧几何，焦点显露与 overlay 放置用目标几何。
- 确定性时钟是唯一时间输入；`prefers-reduced-motion` 跳过过渡。
- `@keyframes`、`@starting-style` 与 presence 走同一阶段。

## 后果

- 取代 0052 的"动画布局本身"非目标与 paint-only 过渡范围。
- 布局过渡期间每帧有重排、发射与 damage；滚动与虚拟化列表里的过渡要按帧验证。
- UIA 边界在过渡期间随帧变化，Narrator 与自动化测试要按当前帧几何断言。

## 考虑过的选项

- **保持 paint-only**：shadcn 的宽度与网格折叠过渡写不出来。
- **业务 Signal 每帧驱动**：每帧标脏整个响应式图，违反既有提交模型。
- **用宿主时钟**：黄金与测试不可复现。
