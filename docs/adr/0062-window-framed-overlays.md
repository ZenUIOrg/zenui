---
status: accepted
date: 2026-12-03
---

# 窗口框架 overlay 与模态层

## 背景

ADR-0049 的 overlay 放置以锚点或虚拟锚点为中心：场景独立测量 overlay 内容，再按放置边翻转、shift 并夹到视口安全边距。锚定 popover、menu、tooltip 与 toast 都能用这套几何表达。

窗口内模态对话框需要另一种几何：背板覆盖整个窗口客户区，面板在客户区内居中，而且对话框的模态语义（焦点作用域、背景 inert、指针屏障）必须让背板位于作用域内部。锚点放置做不到这一点：没有锚点的 overlay 是安全边距内的静态浮层，锚定到页面元素则背板尺寸随锚点而不是窗口。

## 决策

- `overlay` intrinsic 增加数据属性 `frame`，当前唯一取值是 `window`。窗口框架的 overlay 根是独立布局根，尺寸显式取视口；子树里的百分比、绝对定位与居中因此相对窗口客户区解析。最终矩形是视口，`ResolvedPlacement` 报告 `anchor_rect = None`、视口可用尺寸与视口中心变换原点。
- 窗口框架与锚点放置互斥：声明 `frame="window"` 时不能再声明 `anchor` 关系、`anchor-x`/`anchor-y` 或 `side`/`align`/`offset`/`collision`；冲突是显式的 `InvalidPlacement`，不静默忽略。
- 窗口框架仍进入窗口 overlay 层，按 `z-index` 与逻辑顺序排序；进入/退出仍由 overlay 根的 `transition-*` 驱动，reduced motion 直接呈现最终状态。
- 模态对话框把 `role="dialog"`/`role="alertdialog"` 与 `modal={true}` 写在窗口框架上，让背板与其下的面板同处一个焦点作用域；面板在框架内用 flex 居中。背板按下是否关闭由组件策略决定，AlertDialog 不挂按下处理器。

## 后果

- Dialog 与后续的 sheet/drawer 共享同一种窗口级框架：边缘面板只需在框架内改用贴边对齐，不需要新的放置词表。
- 对话框的 UIA 边界是窗口客户区而不是面板矩形；标题关系仍给出名称，面板矩形只参与布局与绘制。这是“背板必须位于模态作用域内”的直接代价。
- `frame` 是 overlay 专有数据键；其他 intrinsic 上的同名属性仍是 `UnsupportedAttribute`。
- 场景的锚点放置路径不变；窗口框架是独立分支，不影响既有 overlay 的测量、翻转与 clamp。

## 考虑过的选项

- **用绝对定位的页面元素做背板**：绘制顺序受兄弟顺序影响，无法保证覆盖窗口，也不进入 overlay 层。
- **把面板做成锚定 overlay，背板另做一层**：背板位于面板的焦点作用域之外，会被模态 inert 拒绝指针事件。
- **在组件里读取视口尺寸并生成虚拟锚点**：组件无法获知窗口尺寸，锚点尺寸仍随内容而不是窗口；还让组件依赖几何。
- **新增“居中”放置边**：只解决面板矩形，无法表达铺满窗口的背板与边缘 sheet 的布局根。
