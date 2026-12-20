---
status: superseded-in-part
date: 2026-12-06
supersedes: [0052]
superseded_by: [0087]
---

# 绘制组、变换后的几何消费者与层叠上下文

## 背景

`opacity` 只作用于元素自身的填充，子节点不随之变淡；变换只影响绘制，命中用未变换的矩形，UIA 用裁剪后的布局矩形，damage 却用变换后的 bounds；几何消费者各自读 `rect` 与 `clip`，没有统一的定义。

## 决策

- 绘制流改为 `PaintOp::{Fill, Stroke, Text, Image, PushGroup, PopGroup}`；`opacity < 1`、filter、blend、clip-path 各起一个组。
- 一个图层只接受一个滤镜原语（GaussianBlur、DropShadow、Offset、Flood）；滤镜链用嵌套图层表达；颜色矩阵滤镜需要 shader；`mask` 与 `backdrop-filter` 需要分叉或等待 vello，实现之前解析期拒绝。
- 变换按 CSS Transforms 的顺序合成：`translate`、`rotate`、`scale` 先于 `transform`，原点是 `transform-origin`。
- `transform`、`opacity < 1`、`filter`、`mix-blend-mode`、`clip-path`、`isolation`、`container-type` 与非 auto 的 `z-index` 创建层叠上下文；绘制顺序按层叠上下文树，overlay 根是独立的层。
- damage 是绘制记录序列的差分：新增、移除、重排、几何、裁剪、变换、画刷、文本、图像、组属性、装饰任一变化都取新旧 bounds 的并集；外扩范围包括阴影、text-shadow、outline 与 ring、滤镜、变换后的抗锯齿边缘；caret、选区、预编辑与滚动条参与同一差分；无法证明是超集时回退整帧。
- 几何消费者：命中、拖拽目标用逆变换后的本地矩形；UIA 边界、`ElementRef` 边界查询用变换后的外接矩形 ∩ clip；caret 与 IME 候选窗用变换后的 caret 矩形；焦点显露用目标几何的变换后外接矩形；overlay 锚定放置用锚点变换后的外接矩形；布局与滚动偏移用布局矩形。
- `visibility: hidden` 按节点求值，它继承，后代 `visible` 恢复绘制、命中与 UIA。`pointer-events` 继承，`none` 的子节点继承 `none`，除非显式覆盖。`opacity: 0` 仍可命中。
- `::before` 与 `::after` 是发起元素布局树里的合成子节点，不参与命中与 UIA。

## 后果

- 取代 0052 的"transform 只作用于绘制：布局、hit test、焦点显露与 UIA bounds 使用稳定几何"；几何由布局、变换、裁剪共同决定。
- 组需要连续的绘制区间与 damage 合并，绘制发射要随之改造。
- vello 0.4.0 的 mask 图层与多原语滤镜图是 `unimplemented!`，运行期不得触达。

## 考虑过的选项

- **保持变换只影响绘制**：画出来的与点得到的不是同一个东西。
- **用逐填充 alpha 模拟组透明度**：重叠的子节点会透出彼此，与 CSS 的组语义不符。
- **把滤镜链一次交给 vello**：多原语滤镜图在 0.4.0 里是 `unimplemented!`。
