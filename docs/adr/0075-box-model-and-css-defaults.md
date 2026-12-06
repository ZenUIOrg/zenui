---
status: proposed
date: 2026-12-06
---

# 盒模型与 CSS 默认值

## 背景

盒模型缺 margin，声明的边框宽度只写进绘制样式而不进布局；`display` 只有 `flex` 与 `grid`；尺寸没有 `auto` 与 intrinsic；根是 flex-column + 8pt gap，`view` 与 `form` 是 flex-column + 4/8pt gap，`main` 有 16pt padding；状态变体只能改绘制属性。这些都与 CSS 的盒模型和默认值不一致。

## 决策

- 布局词表补齐：margin（含 `auto`）、逐边边框宽度、`display: block | flow-root | flex | grid | none`、`auto` 与 min-content/max-content/fit-content、分数、rem、负值、逻辑属性、`visibility`、`float`/`clear`。`display: inline*` 解析期拒绝，错误信息给出 `flex w-fit` 这类等效写法。
- 边框宽度进布局输入；`border-style` 为 `none` 或 `hidden` 时 used width 为 0。
- `overflow: auto` 与 `scroll` 都映射到 taffy 的 `Scroll`；滚动条与滚轮链由 ZenUI 的滚动层决定。
- base 原点是 UA 默认加 Tailwind preflight 的子集：每个元素种类 `display: block`；`box-sizing: border-box; margin: 0; padding: 0; border: 0 solid`；根 `line-height: 1.5`、`tab-size: 4`；链接继承颜色与装饰线；`img`、`svg`、`video`、`canvas` 是 block 且 `max-width: 100%`；按钮与输入继承字体、颜色透明、圆角 0；列表去掉标记；表格折叠边框。字体族来自应用的 `TextAssets`。
- 组件固有基底（按钮与输入的尺寸、内边距、边框）放 components 层，用同一套词表表达，可被作者规则覆盖。
- `rem` 是根字号，默认 16pt；系统文本缩放放大最终字号与 `em` 解析出的几何，固定 `px` 不变；媒体与容器查询里的 `rem` 用根字号的初始值。
- 任何条件可设任何属性（`container-type` 除外）。瞬态指针变体改布局时，布局后重新命中，最多两遍；仍不收敛就锁住上一帧成员并给诊断。

## 后果

- 全部黄金重定基线一次；现有应用布局变化，`flex`、`block`、`hidden` 的语义回到 CSS。
- `hover:w-40`、`dark:hidden` 可写；悬停改布局多一次重新命中。
- shadcn 配方里的 `inline-flex` 改写成 `flex w-fit`。
- taffy 0.15.1 默认特性已含 block、float 与 calc 布局，不需要新的布局引擎。

## 考虑过的选项

- **保留 flex-column 默认值**：第二套默认值权威，web 开发者写的 `flex`、`block` 语义失效。
- **状态变体只改绘制属性**：第二套语义；边框宽度进布局后，`hover:border-*` 立刻与它冲突。
- **另加一套"布局属性"分类**：与现有的 `is_paint` 分类一样会在边框宽度上出错。
- **把 `inline-*` 降级成块级**：静默改变布局，宽度从收缩变成撑满。
