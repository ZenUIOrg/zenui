---
status: accepted
date: 2026-12-01
---

# Overlay 层、层叠与锚点放置

## 背景

当前没有窗口内 overlay：菜单、托盘与文件对话框是原生表面；组件层没有 popup、tooltip、popover 或 in-window dialog。若每个组件自己在父容器里绝对定位，绘制顺序、命中顺序、锚点翻转、滚动跟随与 UIA 结构都会各自分叉。

## 决策

- 引入窗口内 overlay 层：overlay 节点在逻辑树中保持声明位置，但绘制与命中提升到窗口 overlay 层，位于页面内容之后绘制、之前命中。UIA 仍按逻辑树发布。
- 引入 stacking context 与 z-index；overlay 层是顶层 stacking context，嵌套 overlay 按打开顺序与 z-index 排序。
- overlay 用 `anchor={ElementRef}` 锚定元素，或用虚拟锚点（指针位置）服务上下文菜单。锚点解析由场景在布局后完成，组件不读取几何。
- 放置采用两阶段布局：先布局页面并测量 overlay 内容，再按 placement 依次尝试、翻转到对侧、沿交叉轴 shift、clamp 到 viewport 安全边距；空间不足时设置 max-height 并启用 overlay 内部滚动。
- 场景输出 `ResolvedPlacement`：side、align、anchor rect、available size、transform origin；供箭头、样式与进出场动画使用。damage、hit test 与 UIA bounds 使用最终 rect。
- overlay 栈与焦点 scope 同源：dismiss 从最上层开始；锚点滚出视口时行为层关闭 overlay。
- 第一版只做窗口内 overlay，不建立 popup HWND。原生菜单栏、托盘菜单与文件对话框继续原生；若未来产品需要越出窗口的 popup，可在同一 overlay 契约下增加窗口后端。

## 后果

- Select、Tooltip、Popover、Dialog、Menu、Toast 共享同一套放置、层叠、dismiss 与动画钩子。
- 单一 HWND、单一 UIA 根与单一焦点权威保持不变；不存在第二套窗口生命周期。
- 组件不能锚定到窗口外；这是明确的产品边界，不是临时限制。
- 嵌套 overlay、滚动容器内锚点与 anchor 跟随都需要场景与行为层测试。

## 考虑过的选项

- **每个 popup 单独 HWND**：越界能力更强，但引入第二套 surface、焦点、UIA 与 DPI 生命周期；原生菜单已覆盖 OS 级菜单。
- **组件在父容器内绝对定位**：绘制顺序会被后续兄弟覆盖，无法统一翻转与 clamp。
- **全部 popup 都交给原生菜单**：tooltip、popover、dialog 与组合框无法表达富内容与自绘视觉。
