---
status: accepted
date: 2026-12-01
---

# UIA 契约矩阵与真实性

## 背景

当前 UIA 只覆盖 10 个 ControlType 与 Invoke、Toggle、Value、Text、Scroll 五个 pattern。组件库将引入 radio、switch、combobox、tabs、dialog、tooltip、table、tree、toast 等角色；如果继续按需补 pattern，容易出现“控件看起来能用、辅助技术实际不能操作”或“暴露了 pattern 但调用报错”的情况。

## 决策

- 每个出货控件都有一份 UIA 契约：ControlType、Patterns、Properties、Events、键盘与动作矩阵；契约随组件文档与测试一起维护。
- Pattern 必须真实：不暴露做不到的 pattern；不支持的方法显式返回 `UIA_E_NOTSUPPORTED`，不静默成功或崩溃。
- 补齐 Selection/SelectionItem、ExpandCollapse、RangeValue、Grid/GridItem、Table/TableItem、Scroll/ScrollItem、Window/模态、ToolTip、Menu、LiveRegion 相关 pattern、属性与事件；Tree/TreeItem 角色通过 ExpandCollapse、Selection 与 ScrollItem 组合暴露，没有独立的 Tree pattern。
- 写操作继续走每窗口动作队列，在 UI 线程按最新快照重验；provider 线程不修改界面。
- 属性覆盖 Name、AutomationId、ControlType、BoundingRectangle、IsEnabled、IsKeyboardFocusable、HasKeyboardFocus、IsOffscreen、HelpText、AccessKey、AcceleratorKey、PositionInSet、SizeOfSet、Level、Orientation、IsRequiredForForm、ItemStatus、Value、ToggleState、SelectionItem.IsSelected、ExpandCollapseState 与 RangeValue。`labeled-by`/`described-by` 语义在派生名称与 HelpText 中兑现，不额外暴露 UIA LabeledBy/DescribedBy 关系属性。
- 事件覆盖 StructureChanged、PropertyChanged、FocusChanged、Selection/Expand/Range/Value/Window/Menu/ToolTip/LiveRegion 事件；文本变化经 Value/PropertyChanged 或结构事件发布；事件合并，后台窗口不投递焦点事件。
- 验证分层：自动化 UIA client 在隐藏窗口上查找、读取与调用 pattern；Narrator、Inspect、Accessibility Insights 与真实 IME 做人工矩阵。headless 测试只证明树与动作队列，不冒充真实辅助技术。

## 后果

- 组件发布前必须补齐自己的 UIA 行；新增 Role 会强制补映射。
- Windows 宿主 accessibility 层显著扩展；模式实现与状态事件需要与场景/快照同步。
- 真实辅助技术验收成为组件 Definition of Done 的一部分，但不阻塞其它组件的实现。
- 不追求 UIA 全量 legacy pattern；可操作性与真实性优先。

## 考虑过的选项

- **按需补最小 pattern**：组件层会出现大量“暂时不可用”的控件，辅助技术用户无法完成基本工作流。
- **追求整本 UIA 规范**：大量 legacy 与不适用的 pattern，维护成本高且没有用户价值。
- **只做手动验收**：无法在 CI 中防止 pattern 回归。
