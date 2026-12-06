---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0077, 0079]
---

# Renderer 拥有的动效、阴影与变换

## 背景

当前绘制只有实心填充、描边、圆角、文本与 caret/selection；没有帧 ticker、过渡、阴影或变换。组件库的 overlay 进出场、hover 过渡与视觉层级都需要这些能力，但动画不应把每帧写入业务响应式图，也不应改变命中与 UIA 的稳定几何。

## 决策

- renderer 拥有动画时钟、ticker 与插值：只有存在活动动画时保持帧调度，空闲停帧。
- 样式支持 paint 过渡（颜色、透明度、圆角、阴影）与 paint transform（translate/scale）；overlay 支持进入前、进入中、退出中状态，退出完成后才卸载。
- 绘制原语增加 box-shadow（偏移、模糊、扩散、颜色）与子树 paint transform；damage 包含阴影与变换后的可视范围。
- transform 只作用于绘制：布局、hit test、焦点显露与 UIA bounds 使用稳定几何；退出阶段可显式禁用命中。
- 系统减少动态（prefers-reduced-motion）或高对比度偏好可以跳过或缩短过渡；这不改变组件的最终状态。
- 业务状态仍由 Signal/Memo 提供目标值；renderer 只负责中间帧与资源生命周期，不拥有第二份业务状态。

## 后果

- overlay、dialog、toast、hover 与 focus 过渡拥有统一实现，组件不各自启动计时器或写 Signal。
- GPU 绘制、damage、场景缓存与 UIA 几何需要明确区分“稳定布局”与“视觉变换”。
- 动画测试需要确定性时钟；headless 与离屏回归可以在无真实帧的情况下推进时间。
- 阴影与变换扩大绘制边界，damage 合并与裁剪必须覆盖这些范围。

## 考虑过的选项

- **不做动效**：不影响正确性，但组件视觉层级与交互反馈不完整；既然目标是完整 UI 层，不接受。
- **业务 Signal 驱动每帧动画**：每帧标脏整个响应式图，违反既有提交模型。
- **动画布局本身**：hit、焦点与文本几何随帧变化，复杂且容易与 UIA 不一致；第一版只动 paint。
